//! Generic HTTP bridge for optional `super_plugin_http_v1` exports.
//!
//! Plugins contribute extra API routes (`list_routes` + `handle_api`) that are
//! merged into the core router and guarded by the single core auth middleware.
//! Authentication, RBAC, and operation audit are core-owned; the ABI has no
//! auth hooks.

use crate::SystemPaths;
use crate::plugin::loader::PluginRuntime;
use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::MethodRouter,
};
use common::UserContext;
use common::plugin_http_abi::{HTTP_PLUGIN_API_VERSION, HTTP_PLUGIN_SYMBOL, SuperPluginHttpV1};
use libloading::Library;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::CString;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tracing::warn;

#[derive(Clone)]
struct HttpPluginHandle {
    init: Option<common::plugin_http_abi::HttpInitFn>,
    handle_api: common::plugin_http_abi::HttpApiFn,
}

#[derive(Debug, Deserialize)]
struct RouteSpec {
    method: String,
    path: String,
}

impl HttpPluginHandle {
    fn from_vtable(vtable: SuperPluginHttpV1) -> anyhow::Result<Self> {
        if vtable.api_version != HTTP_PLUGIN_API_VERSION {
            anyhow::bail!(
                "HTTP plugin API version {} != host {}",
                vtable.api_version,
                HTTP_PLUGIN_API_VERSION
            );
        }
        Ok(Self {
            init: vtable.init,
            handle_api: vtable
                .handle_api
                .ok_or_else(|| anyhow::anyhow!("HTTP plugin missing handle_api"))?,
        })
    }

    fn init(&self, config_json: &str) -> anyhow::Result<()> {
        let Some(init) = self.init else {
            return Ok(());
        };
        let cstr = CString::new(config_json)?;
        // SAFETY: `cstr` is a valid NUL-terminated `CString` that outlives the
        // call; `init` is a checked vtable entry point (api_version verified).
        let code = unsafe { init(cstr.as_ptr()) };
        if code != 0 {
            anyhow::bail!("HTTP plugin init failed ({code})");
        }
        Ok(())
    }

    /// Run a blocking plugin FFI call on the blocking pool with a wall-clock
    /// budget. `None` means the call did not complete in time.
    ///
    /// All FFI entry points are wrapped here: without the timeout a plugin
    /// that never returns pins a blocking-pool thread forever, and enough
    /// concurrent stuck calls starve the pool (API-wide hang).
    async fn bounded_ffi<T, F>(&self, f: F) -> Option<T>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        // Ok(Ok(v)) = answered in time; timeout or JoinError (which includes a
        // panicking call — though plugin-side guards should prevent that) both
        // collapse to `None`, the fail-closed "no answer" signal.
        match tokio::time::timeout(ffi_timeout(), tokio::task::spawn_blocking(f)).await {
            Ok(Ok(v)) => Some(v),
            _ => None,
        }
    }

    async fn call_api(
        &self,
        method: &str,
        path: &str,
        body: &str,
        ctx_json: &str,
    ) -> Option<ApiCallOutcome> {
        let method_c = CString::new(method).unwrap_or_default();
        let path_c = CString::new(path).unwrap_or_default();
        let body_c = CString::new(body).unwrap_or_default();
        let ctx_c = CString::new(ctx_json).unwrap_or_default();
        let handle_api = self.handle_api;
        let mut buf = vec![0u8; PLUGIN_API_BUF_LEN];
        // SAFETY: the four input pointers are valid NUL-terminated `CString`s
        // and `buf` is a valid writable buffer of `buf.len()` bytes, all
        // outliving the call; the ABI contract is that the plugin writes a
        // NUL-terminated response of at most `buf.len()` bytes.
        self.bounded_ffi(move || {
            let status = unsafe {
                (handle_api)(
                    method_c.as_ptr(),
                    path_c.as_ptr(),
                    body_c.as_ptr(),
                    ctx_c.as_ptr(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            match buf.iter().position(|&b| b == 0) {
                Some(nul) => ApiCallOutcome::Answered {
                    status: status as u16,
                    body: String::from_utf8_lossy(&buf[..nul]).into_owned(),
                },
                // No NUL anywhere: the plugin filled the whole buffer, so the
                // response did not fit (ABI writes NUL-terminated output).
                // Surfaced instead of silently returning truncated JSON.
                None => ApiCallOutcome::BufferExhausted,
            }
        })
        .await
    }
}

/// Response buffer for plugin `handle_api` calls on the request hot path.
/// Transient per in-flight plugin request; sized for typical JSON payloads
/// (notification config, delivery history). Larger answers fail closed rather
/// than truncating — a true streaming contract needs an ABI version bump.
const PLUGIN_API_BUF_LEN: usize = 256 * 1024;

/// Outcome of one bounded plugin `handle_api` call.
enum ApiCallOutcome {
    /// Plugin answered within the buffer (NUL-terminated).
    Answered { status: u16, body: String },
    /// Response exceeded `PLUGIN_API_BUF_LEN` (no NUL terminator) — fail
    /// closed instead of returning silently truncated JSON.
    BufferExhausted,
}

/// Wall-clock budget for a plugin FFI call on the request hot path.
///
/// These calls block a host OS thread (spawn_blocking) for the full duration;
/// a plugin that never returns would otherwise pin that thread forever and,
/// under enough concurrent slow requests, starve the blocking pool and hang
/// the whole API. On timeout the host answers fail-closed (5xx) and abandons
/// the call — the plugin thread may still finish later and its answer is
/// discarded.
pub const PLUGIN_FFI_TIMEOUT: Duration = Duration::from_secs(10);

/// Test-only override for `PLUGIN_FFI_TIMEOUT` (milliseconds); 0 = use default.
static FFI_TIMEOUT_MS_OVERRIDE: AtomicU64 = AtomicU64::new(0);

fn ffi_timeout() -> Duration {
    match FFI_TIMEOUT_MS_OVERRIDE.load(Ordering::Relaxed) {
        0 => PLUGIN_FFI_TIMEOUT,
        ms => Duration::from_millis(ms),
    }
}

fn is_core_reserved_route(method: &str, path: &str) -> bool {
    matches!(
        (method.to_uppercase().as_str(), path),
        ("GET", "/api/v1/system/license")
    )
}

fn load_http_vtable(library: &Library) -> Option<SuperPluginHttpV1> {
    // SAFETY: symbol must match `SuperPluginHttpV1` ABI when present.
    unsafe {
        let symbol: Result<libloading::Symbol<unsafe extern "C" fn() -> SuperPluginHttpV1>, _> =
            library.get(HTTP_PLUGIN_SYMBOL);
        symbol.ok().map(|s| s())
    }
}

fn list_routes(vtable: &SuperPluginHttpV1) -> anyhow::Result<Vec<RouteSpec>> {
    let Some(list_routes) = vtable.list_routes else {
        anyhow::bail!("HTTP plugin missing list_routes");
    };
    let mut buf = vec![0u8; 8192];
    // SAFETY: `buf` is a valid writable buffer of `buf.len()` bytes for the
    // duration of the call; the ABI contract is that the plugin writes a
    // NUL-terminated route list of at most `buf.len()` bytes and returns the
    // number of bytes written.
    let n = unsafe { list_routes(buf.as_mut_ptr().cast(), buf.len()) } as usize;
    if n == 0 || n >= buf.len() {
        anyhow::bail!("HTTP plugin list_routes returned empty buffer");
    }
    let nul = buf[..n].iter().position(|&b| b == 0).unwrap_or(n);
    let json = std::str::from_utf8(&buf[..nul])?;
    Ok(serde_json::from_str(json)?)
}

/// Merge plugin HTTP routes into the core router.
///
/// Core routes are registered first; plugins only add non-conflicting paths.
/// Auth, RBAC, and audit stay in the core middleware chain wrapping the whole
/// router, so plugin routes inherit the same single gate.
pub fn attach_http_plugins(
    router: Router,
    runtime: &PluginRuntime,
    paths: &SystemPaths,
) -> anyhow::Result<Router> {
    let loaded_plugins: Vec<_> = runtime
        .plugin_versions
        .iter()
        .map(|(id, version)| {
            serde_json::json!({
                "id": id,
                "version": version,
            })
        })
        .collect();
    let init_json = serde_json::json!({
        "super_root": paths.root,
        "loaded_plugins": loaded_plugins,
    });
    let init_payload = init_json.to_string();

    let mut plugin_routes: Vec<(RouteSpec, Arc<HttpPluginHandle>)> = Vec::new();

    for plugin_id in &runtime.loaded_ids {
        let Some(library) = runtime.library(plugin_id) else {
            continue;
        };
        let Some(vtable) = load_http_vtable(library) else {
            continue;
        };

        let routes = list_routes(&vtable)?;
        let handle = Arc::new(HttpPluginHandle::from_vtable(vtable)?);
        handle.init(&init_payload)?;

        for route in routes {
            if is_core_reserved_route(&route.method, &route.path) {
                warn!(
                    "Skipping plugin route {} {} (handled by super-core)",
                    route.method, route.path
                );
                continue;
            }
            plugin_routes.push((route, handle.clone()));
        }
    }

    if plugin_routes.is_empty() {
        return Ok(router);
    }

    let mut grouped: HashMap<String, (Arc<HttpPluginHandle>, Vec<String>)> = HashMap::new();
    for (route, handle) in plugin_routes {
        let entry = grouped
            .entry(route.path.clone())
            .or_insert_with(|| (handle, Vec::new()));
        entry.1.push(route.method.to_uppercase());
    }

    let mut plugin_router = Router::new();
    for (path, (handle, methods)) in grouped {
        let mut method_router = MethodRouter::new();
        for method in methods {
            let handler = plugin_api_handler;
            method_router = match method.as_str() {
                "GET" => method_router.get(handler),
                "POST" => method_router.post(handler),
                "PUT" => method_router.put(handler),
                "DELETE" => method_router.delete(handler),
                "PATCH" => method_router.patch(handler),
                other => {
                    warn!("Unsupported HTTP method '{}' for {}", other, path);
                    method_router
                }
            };
        }
        plugin_router = plugin_router.route(&path, method_router.with_state(handle));
    }

    Ok(router.merge(plugin_router))
}

async fn plugin_api_handler(
    State(handle): State<Arc<HttpPluginHandle>>,
    req: axum::extract::Request,
) -> Response {
    let method = req.method().as_str().to_string();
    // Include query string so plugins can filter list endpoints (path matching
    // already happened without the query; plugins parse `path?a=b` themselves).
    let path = match req.uri().query() {
        Some(q) if !q.is_empty() => format!("{}?{q}", req.uri().path()),
        _ => req.uri().path().to_string(),
    };
    // The core auth middleware injects the authenticated UserContext; plugins
    // receive it as JSON (empty when the gate is open / loopback).
    let ctx_json = req
        .extensions()
        .get::<UserContext>()
        .map(|u| serde_json::to_string(u).unwrap_or_default())
        .unwrap_or_default();
    let body = axum::body::to_bytes(req.into_body(), 1024 * 1024)
        .await
        .unwrap_or_default();
    let body_str = String::from_utf8_lossy(&body);
    // `None` = plugin did not answer within PLUGIN_FFI_TIMEOUT: fail closed.
    match handle.call_api(&method, &path, &body_str, &ctx_json).await {
        Some(ApiCallOutcome::Answered { status, body }) => api_response(status, body),
        Some(ApiCallOutcome::BufferExhausted) => {
            warn!(
                "Plugin API response exceeded the {PLUGIN_API_BUF_LEN}-byte buffer: {method} {path}"
            );
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({
                    "status": "error",
                    "message": "plugin response exceeded the host buffer",
                })),
            )
                .into_response()
        }
        None => {
            warn!("Plugin API call timed out: {method} {path}");
            (
                StatusCode::GATEWAY_TIMEOUT,
                Json(serde_json::json!({
                    "status": "error",
                    "message": "plugin handler timed out",
                })),
            )
                .into_response()
        }
    }
}

fn api_response(status: u16, body: String) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if body.is_empty() {
        return code.into_response();
    }
    let mut resp = Response::new(axum::body::Body::from(body));
    *resp.status_mut() = code;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    resp
}

#[cfg(test)]
#[path = "tests/http_host_tests.rs"]
mod http_host_tests;
