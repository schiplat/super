use anyhow::Context;
use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, Uri},
    middleware::Next,
    response::{IntoResponse, Response},
};
use clap::Parser;
use common::config::ServerConfig;
use common::license::{LicenseInfo, superd_within_license};
use common::{
    claim_pidfile, release_pidfile, resolve_daemonize, resolve_pidfile_path, should_write_pidfile,
    under_systemd,
};
use std::path::{Path, PathBuf};
use super_core::{
    ManagerHandle, api, auth, bootstrap,
    plugin::{
        PluginHost, attach_http_plugins, enforce_license_degradation_policy,
        log_license_degradation,
    },
    resolve_root,
};
use tokio::signal;

#[cfg(unix)]
mod daemonize;
mod embedded_ui;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Parser)]
#[command(
    name = "superd",
    version = VERSION,
    about = "Project Super daemon",
    long_about = "Long-running process manager. Configuration: $SUPER_ROOT/conf/super.toml\n\
Docs: https://super.docs.sconts.com/docs/"
)]
struct Cli {
    /// Self-daemonize (Unix). Overrides `[server].daemon = false`.
    #[arg(long, conflicts_with = "foreground")]
    daemon: bool,

    /// Stay in the foreground (default). Overrides `[server].daemon = true`.
    /// Use under systemd/Docker.
    #[arg(long, conflicts_with = "daemon")]
    foreground: bool,

    /// Pidfile path (absolute or relative to SUPER_ROOT).
    /// When daemonizing and unset, defaults to run/superd.pid.
    #[arg(long, value_name = "PATH")]
    pidfile: Option<PathBuf>,
}

async fn ui_fallback_handler(
    uri: Uri,
    method: axum::http::Method,
    auth_required: bool,
    is_licensed: bool,
) -> Response {
    let path = uri.path();
    if path.starts_with("/api/")
        || path.starts_with("/health")
        || path.starts_with("/metrics")
        || path.starts_with("/ws")
    {
        return StatusCode::NOT_FOUND.into_response();
    }

    // The UI is read-only: anything but GET/HEAD is a genuine miss.
    if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return StatusCode::NOT_FOUND.into_response();
    }

    // Real assets are always served when they exist. Only a MISS may fall
    // back to index.html, and only for document-style paths (extension-less,
    // outside /assets/): a stale hashed asset or /favicon.ico must 404 rather
    // than return HTML browsers then parse as a module.
    let last_segment = path.rsplit('/').next().unwrap_or("");
    let spa_fallback_allowed = !path.starts_with("/assets/") && !last_segment.contains('.');
    let file_path =
        common::sanitize_ui_asset_path(path).unwrap_or_else(|| "index.html".to_string());

    let inject = |raw: &[u8], auth: bool, lic: bool| inject_ui_config(raw, auth, lic);

    // Dashboard embedded in this binary (single source of truth).
    if let Some(resp) = embedded_ui::response(&file_path, auth_required, is_licensed, inject) {
        return resp;
    }

    if spa_fallback_allowed {
        return embedded_ui::spa_index(auth_required, is_licensed, inject);
    }
    StatusCode::NOT_FOUND.into_response()
}

/// Inject shell config into index.html.
fn inject_ui_config(raw_html: &[u8], auth_required: bool, is_licensed: bool) -> bytes::Bytes {
    let html_str = String::from_utf8_lossy(raw_html);
    let edition = if is_licensed { "licensed" } else { "oss" };
    let config_js = format!(
        "window.__SUPER_CONFIG__ = {{ edition: '{edition}', auth_required: {auth_required}, version: '{VERSION}' }};",
        auth_required = auth_required,
    );
    let mut injected = html_str.replace("window.__SUPER_CONFIG__ = defaultConfig;", &config_js);
    if injected == html_str {
        injected = html_str.replace("// __INJECT_CONFIG__", &config_js);
    }
    bytes::Bytes::from(injected.into_bytes())
}

/// Pre-register the shutdown signal handlers and return a future that
/// completes when the internal channel, Ctrl+C, or SIGTERM fires. On Unix the
/// handlers are registered here, so an installation failure surfaces as a
/// startup error (`?`) instead of a panic inside the shutdown future.
fn shutdown_signal(
    mut rx: tokio::sync::broadcast::Receiver<()>,
    manager: ManagerHandle,
) -> anyhow::Result<impl std::future::Future<Output = ()>> {
    #[cfg(unix)]
    let mut terminate = signal::unix::signal(signal::unix::SignalKind::terminate())
        .context("failed to install SIGTERM handler")?;
    #[cfg(unix)]
    let mut interrupt = signal::unix::signal(signal::unix::SignalKind::interrupt())
        .context("failed to install Ctrl+C (SIGINT) handler")?;
    #[cfg(not(unix))]
    let ctrl_c = signal::ctrl_c();

    Ok(async move {
        tokio::select! {
            _ = rx.recv() => {
                tracing::info!("Internal shutdown signal received. Web server stopping.");
            },
            _ = async move {
                #[cfg(unix)]
                interrupt.recv().await;
                #[cfg(not(unix))]
                if let Err(e) = ctrl_c.await {
                    tracing::error!("Ctrl+C handler failed to install (shutting down): {e}");
                }
            } => {
                tracing::info!("Received Ctrl+C. Initiating graceful shutdown...");
                if let Err(e) = manager.shutdown().await {
                    tracing::error!("Manager shutdown failed: {}", e);
                }
            },
            _ = async move {
                #[cfg(unix)]
                terminate.recv().await;
                #[cfg(not(unix))]
                std::future::pending::<()>().await;
            } => {
                tracing::info!("Received SIGTERM. Initiating graceful shutdown...");
                if let Err(e) = manager.shutdown().await {
                    tracing::error!("Manager shutdown failed: {}", e);
                }
            },
        }
    })
}

/// Inject baseline security headers on every response. API/WS responses pass
/// through untouched (JSON + token auth need no HTML hardening); UI assets
/// get the standard browser hardening set. The dashboard is same-origin only
/// (it talks to `/api/v1` from the same host); connect-src/self and
/// style-src/inline cover Vite's runtime-injected styles.
///
/// Applied as middleware rather than inside each asset responder so plugin
/// UI bundles and the OSS embed cannot drift apart.
async fn ui_security_headers_middleware(req: axum::extract::Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/")
        || req.uri().path().starts_with("/health")
        || req.uri().path().starts_with("/metrics")
        || req.uri().path().starts_with("/ws");
    let mut resp = next.run(req).await;
    if is_api {
        return resp;
    }
    let headers = resp.headers_mut();
    for (name, value) in [
        ("X-Content-Type-Options", "nosniff"),
        ("X-Frame-Options", "DENY"),
        ("Referrer-Policy", "no-referrer"),
        (
            "Content-Security-Policy",
            // `unsafe-inline` for scripts is required by the shell contract:
            // superd injects `window.__SUPER_CONFIG__` as an inline <script>
            // into index.html (see inject_ui_config), and a static CSP cannot
            // pin a per-response hash because the injected values vary. Same-origin
            // `self` still governs every external script; the high-value
            // vectors stay closed (object-src 'none', base-uri 'none',
            // frame-ancestors 'none').
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
             img-src 'self' data:; font-src 'self'; connect-src 'self' ws: wss:; \
             object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
        ),
    ] {
        if let Ok(v) = value.parse::<HeaderValue>() {
            headers.insert(name, v);
        }
    }
    resp
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let root = resolve_root();
    let (config_daemon, config_pidfile) = peek_server_daemon_settings(&root);
    let daemonize = resolve_daemonize(cli.foreground, cli.daemon, config_daemon);
    let explicit_pidfile = cli.pidfile.is_some() || config_pidfile.is_some();
    let write_pid = should_write_pidfile(daemonize, explicit_pidfile);
    let pidfile_path = if write_pid {
        Some(resolve_pidfile_path(
            &root,
            cli.pidfile.as_deref().or(config_pidfile.as_deref()),
        ))
    } else {
        None
    };

    if daemonize {
        #[cfg(not(unix))]
        {
            anyhow::bail!("self-daemonize (--daemon / [server].daemon) is only supported on Unix");
        }
        #[cfg(unix)]
        {
            if under_systemd() {
                anyhow::bail!(
                    "daemonize is enabled but this process was started by systemd \
                     (INVOCATION_ID/NOTIFY_SOCKET set). Set [server].daemon = false and use \
                     Type=simple with a foreground ExecStart (e.g. superd --foreground)."
                );
            }
            if daemonize::is_pid1() {
                anyhow::bail!(
                    "refusing to daemonize as PID 1 (container/init). Run in the foreground."
                );
            }
            if let Some(ref path) = pidfile_path {
                daemonize::preflight_pidfile(path)?;
            }
            daemonize::daemonize()?;
        }
    }

    if let Some(ref path) = pidfile_path {
        claim_pidfile(path, std::process::id() as i32)?;
    }

    let pidfile_for_cleanup = pidfile_path.clone();
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main());

    if let Some(ref path) = pidfile_for_cleanup {
        release_pidfile(path, std::process::id() as i32);
    }
    result
}

/// Read only `[server].daemon` / `[server].pidfile` before full bootstrap.
fn peek_server_daemon_settings(root: &Path) -> (bool, Option<PathBuf>) {
    let path = root.join("conf/super.toml");
    let Ok(content) = std::fs::read_to_string(&path) else {
        return (false, None);
    };
    let Ok(cfg) = toml::from_str::<ServerConfig>(&content) else {
        // Full bootstrap will surface parse errors.
        return (false, None);
    };
    (cfg.server.daemon, cfg.server.pidfile)
}

async fn async_main() -> anyhow::Result<()> {
    let root = resolve_root();

    let plugin_host = PluginHost::discover(&root, VERSION);
    let licensed_plugins = plugin_host.licensed_plugins.clone();
    let loaded_plugins = plugin_host.loaded_plugins.clone();
    let is_licensed = plugin_host.is_licensed();
    let mut plugin_runtime = plugin_host.runtime;
    let extension = plugin_runtime.take_extension();

    let core = bootstrap(extension).await?;

    // Operation audit (logs/audit.jsonl authoritative, audit.log legacy mirror).
    let audit_config = auth::audit::AuditConfig::resolve(
        &core.paths.log_dir,
        &core.paths.root,
        &core.config.audit,
    )?;
    auth::audit::install_with_config(
        auth::audit::AuditLog::new(audit_config.clone()),
        audit_config,
    );
    // Security alerts: threshold rules + sensitive auth events become
    // SystemEvent::AuditAlert and flow into event hooks / the notify plugin.
    auth::alerts::configure(&core.config.audit);
    let manager_for_alerts = core.manager_handle.clone();
    auth::alerts::install_sink(std::sync::Arc::new(move |event| {
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let handle = manager_for_alerts.clone();
            rt.spawn(async move {
                let _ = handle.emit_event(event).await;
            });
        }
    }));

    let config_path = root.join("conf").join("super.toml");
    // Failed-auth throttling for the single core gate.
    super_core::auth::AuthThrottle::configure_shared(
        core.config.server.auth_max_failures,
        std::time::Duration::from_secs(core.config.server.auth_failure_window),
    );

    if let Some(reason) = plugin_host.license_degraded_reason.as_deref() {
        enforce_license_degradation_policy(
            reason,
            &core.config,
            &plugin_host.installed_plugins,
            &config_path,
        )?;
        log_license_degradation(reason);
    }

    if is_licensed {
        tracing::info!(
            "Licensed plugins active: {:?} (loaded: {:?})",
            licensed_plugins,
            loaded_plugins
        );
    }

    let license_info = plugin_host.claims.as_ref().map(|claims| {
        let mut info = LicenseInfo::from(claims);
        info.plugin_versions = plugin_runtime.plugin_versions.clone();
        info.superd_version = Some(VERSION.to_string());
        info.version_in_range = Some(superd_within_license(claims, VERSION));
        info
    });
    if license_info.is_some() {
        tracing::info!("License API enabled at GET /api/v1/system/license");
    } else {
        tracing::warn!("No license in AppState; GET /api/v1/system/license will return 404");
    }

    // Spare sender so a second listener can subscribe to the same shutdown signal.
    let extra_shutdown_tx = core.shutdown_tx.clone();

    // Branding lives beside the auth store in the instance data directory.
    let branding_dir = core
        .paths
        .auth_db_file
        .parent()
        .map(|data| data.join("branding"))
        .unwrap_or_else(|| core.paths.root.join("data").join("branding"));
    let base_router = api::make_api_router(
        core.manager_handle.clone(),
        core.log_tx,
        core.shutdown_tx,
        core.config.clone(),
        true,
        license_info,
        branding_dir,
    );

    let mut api_router = attach_http_plugins(base_router, &plugin_runtime, &core.paths)?;

    let auth_required;

    // Exactly one gate — SSO when enabled, else the static secret, else none
    // (loopback only). The SSO store is opened even when SSO is off so the Web
    // UI can enable it without a restart. Licensed mode uses the same gate.
    {
        let loopback = common::is_loopback_bind_host(&core.config.server.host);
        let secret = auth::non_empty_auth_secret(core.config.server.auth_secret.as_deref());

        let mut sso_runtime: Option<std::sync::Arc<auth::sso::SsoRuntime>> = None;
        let mut sso_problem: Option<String> = None;
        match auth::AuthStore::open(&core.paths.auth_db_file).await {
            Ok(store) => {
                let store = std::sync::Arc::new(store);
                match auth::sso::SsoRuntime::load(store).await {
                    Ok(runtime) => sso_runtime = Some(std::sync::Arc::new(runtime)),
                    Err(e) => {
                        sso_problem = Some(format!("SSO configuration is unreadable: {e}"));
                    }
                }
            }
            Err(e) => {
                // A store that existed but cannot be opened may have held the
                // only gate; treat it as a broken SSO configuration. A failed
                // first-time creation just means no SSO this run.
                if core.paths.auth_db_file.exists() {
                    sso_problem = Some(format!("SSO store is unreadable: {e}"));
                } else {
                    tracing::warn!(
                        path = %core.paths.auth_db_file.display(),
                        error = %e,
                        "SSO store unavailable; continuing without SSO"
                    );
                }
            }
        }

        if let Some(runtime) = &sso_runtime
            && runtime.enabled()
        {
            match runtime.store().load_secret().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    sso_problem =
                        Some("SSO is enabled but the OIDC client secret is missing".into());
                }
                Err(e) => {
                    sso_problem = Some(format!("SSO client secret is unreadable: {e}"));
                }
            }
        }

        // Break-glass: an unreadable SSO configuration falls back to the
        // dormant static secret. Without one there is no way in, so refuse to
        // start rather than serving an API nobody can authenticate to.
        if let Some(problem) = &sso_problem {
            tracing::error!(problem, "SSO is unusable at startup");
            if secret.is_none() {
                anyhow::bail!(
                    "{problem}; set [server].auth_secret in conf/super.toml (break-glass) \
                     or fix data/auth.db"
                );
            }
            tracing::warn!(
                "falling back to [server].auth_secret (break-glass); fix the SSO store and restart"
            );
        }

        let sso_enabled = sso_problem.is_none()
            && sso_runtime
                .as_ref()
                .is_some_and(|runtime| runtime.enabled());
        let gate = auth::AuthGate::resolve(secret.as_deref(), sso_enabled);
        if gate == auth::AuthGate::None && !loopback {
            anyhow::bail!(
                "Refusing to bind to {} without authentication. \
                 Set [server].auth_secret in conf/super.toml, bind to 127.0.0.1, or configure SSO.",
                core.config.server.host
            );
        }

        let state = auth::AuthState::with_sso(
            secret,
            sso_runtime.clone(),
            gate,
            !loopback,
            core.auth_secret_source.map(str::to_string),
        );
        api_router = auth::install_core_auth(api_router, state.clone());
        auth_required = gate.requires_auth();

        match gate {
            auth::AuthGate::CoreSecret => {
                tracing::info!("API auth using [server].auth_secret from conf/super.toml")
            }
            auth::AuthGate::Sso => tracing::info!("API auth using SSO (OIDC) sessions"),
            auth::AuthGate::None => tracing::warn!("API is unauthenticated (loopback bind)"),
        }
        tracing::info!("Core HTTP auth middleware active");

        if let Some(runtime) = sso_runtime {
            // Out-of-process writers (CLI --offline, manual edits) bump the
            // config revision; poll it instead of watching files, which do not
            // move predictably in WAL mode.
            let reload_state = state.clone();
            let reload_runtime = runtime.clone();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(5));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    ticker.tick().await;
                    match reload_runtime.reload().await {
                        Ok(true) => match reload_state.refresh_gate() {
                            Ok(gate) => {
                                tracing::info!(gate = ?gate, "SSO configuration reloaded")
                            }
                            Err(e) => tracing::error!(error = %e, "refusing SSO gate change"),
                        },
                        Ok(false) => {}
                        Err(e) => tracing::warn!(error = %e, "could not reload SSO configuration"),
                    }
                }
            });

            #[cfg(unix)]
            {
                let hup_state = state.clone();
                let hup_runtime = runtime.clone();
                tokio::spawn(async move {
                    let mut hup = match tokio::signal::unix::signal(
                        tokio::signal::unix::SignalKind::hangup(),
                    ) {
                        Ok(signal) => signal,
                        Err(e) => {
                            tracing::warn!(error = %e, "could not install SIGHUP handler");
                            return;
                        }
                    };
                    while hup.recv().await.is_some() {
                        match hup_runtime.reload_force().await {
                            Ok(_) => match hup_state.refresh_gate() {
                                Ok(gate) => tracing::info!(
                                    gate = ?gate,
                                    "SSO configuration reloaded (SIGHUP)"
                                ),
                                Err(e) => tracing::error!(error = %e, "refusing SSO gate change"),
                            },
                            Err(e) => tracing::warn!(error = %e, "SIGHUP reload failed"),
                        }
                    }
                });
            }

            // Hourly housekeeping: expired sessions/pending, audit retention.
            let prune_runtime = runtime.clone();
            tokio::spawn(async move {
                if let Err(e) = prune_runtime.prune().await {
                    tracing::warn!(error = %e, "auth housekeeping failed");
                }
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
                loop {
                    ticker.tick().await;
                    if let Err(e) = prune_runtime.prune().await {
                        tracing::warn!(error = %e, "auth housekeeping failed");
                    }
                }
            });
        } else {
            // SIGHUP must never fall through to the default disposition
            // (terminate): an operator following the `kill -HUP` convention
            // with a broken auth.db (no SSO runtime) would kill superd
            // outright. Consume the signal and explain instead.
            #[cfg(unix)]
            tokio::spawn(async move {
                let mut hup =
                    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) {
                        Ok(signal) => signal,
                        Err(_) => return,
                    };
                while hup.recv().await.is_some() {
                    tracing::warn!(
                        "SIGHUP received but the SSO auth runtime is not active; nothing to reload"
                    );
                }
            });
        }
    }

    let auth_flag = auth_required;
    let licensed_flag = is_licensed;
    let app = Router::new()
        .merge(api_router)
        .fallback(move |req: Request| async move {
            let (parts, _body) = req.into_parts();
            ui_fallback_handler(parts.uri, parts.method, auth_flag, licensed_flag).await
        })
        .layer(axum::middleware::from_fn(ui_security_headers_middleware));

    let addr = format!("{}:{}", core.config.server.host, core.config.server.port);
    let server = &core.config.server;
    let socket_cfg = server.socket.as_deref();
    let socket_only = server.socket_only;

    if socket_only && socket_cfg.is_none() {
        anyhow::bail!("[server].socket_only = true requires [server].socket to be set");
    }
    if socket_cfg.is_some() && cfg!(not(unix)) {
        anyhow::bail!(
            "[server].socket requires a Unix platform (macOS/Linux); this build does not support Unix sockets"
        );
    }

    // TCP listener — skipped entirely in socket-only mode, so no network exposure at all.
    let tcp_listener = if socket_only {
        None
    } else {
        if !common::is_loopback_bind_host(&server.host) && !auth_required {
            anyhow::bail!(
                "Refusing to bind to {} without authentication. \
                 Set [server].auth_secret in conf/super.toml, bind to 127.0.0.1, or configure SSO.",
                server.host
            );
        }

        let listener = tokio::net::TcpListener::bind(&addr).await?;
        if auth_required {
            tracing::info!(
                "Superd listening on {} (plugins: {:?}, auth enabled)",
                addr,
                loaded_plugins
            );
        } else if is_licensed {
            tracing::info!(
                "Superd listening on {} (plugins: {:?})",
                addr,
                loaded_plugins
            );
        } else {
            tracing::info!("Superd (OSS) listening on {}", addr);
        }
        Some(listener)
    };

    // Optional Unix socket endpoint (permission-controlled; see bind_unix_socket).
    let unix_socket = match socket_cfg {
        Some(raw) => {
            #[cfg(unix)]
            {
                Some(bind_unix_socket(&resolve_socket_path(&root, raw), &server.socket_mode).await?)
            }
            #[cfg(not(unix))]
            {
                unreachable!("guarded above")
            }
        }
        None => None,
    };

    // Serve TCP and/or Unix socket. Both share the same graceful shutdown signal.
    let serve_result: anyhow::Result<()> = match (tcp_listener, unix_socket) {
        (Some(tcp), Some((unix, sock_path))) => {
            let s1 = shutdown_signal(core.shutdown_rx, core.manager_handle.clone())?;
            let s2 = shutdown_signal(extra_shutdown_tx.subscribe(), core.manager_handle)?;
            let app2 = app.clone();
            let t1 = tokio::spawn(async move {
                axum::serve(
                    tcp,
                    app2.into_make_service_with_connect_info::<std::net::SocketAddr>(),
                )
                .with_graceful_shutdown(s1)
                .await
            });
            let t2 = tokio::spawn(async move {
                axum::serve(unix, app.into_make_service())
                    .with_graceful_shutdown(s2)
                    .await
            });
            t1.await.map_err(anyhow::Error::from)??;
            t2.await.map_err(anyhow::Error::from)??;
            cleanup_unix_socket(&sock_path).await;
            Ok(())
        }
        (Some(tcp), None) => {
            axum::serve(
                tcp,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(shutdown_signal(core.shutdown_rx, core.manager_handle)?)
            .await?;
            Ok(())
        }
        (None, Some((unix, sock_path))) => {
            axum::serve(unix, app.into_make_service())
                .with_graceful_shutdown(shutdown_signal(core.shutdown_rx, core.manager_handle)?)
                .await?;
            cleanup_unix_socket(&sock_path).await;
            Ok(())
        }
        (None, None) => unreachable!("at least one listener is bound"),
    };
    serve_result?;

    Ok(())
}

/// Resolve a configured socket path: absolute stays as-is, relative resolves
/// under `SUPER_ROOT` (like pidfiles).
fn resolve_socket_path(root: &Path, raw: &Path) -> PathBuf {
    if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    }
}

/// Bind the API to a Unix domain socket with strict permission controls:
///
/// - Parent directory is created with 0700 when missing (only the daemon user
///   can create/replace the socket there). A group/other-writable parent is
///   flagged with a warning.
/// - Pre-bind guards: refuses to replace a symlink (hijack vector), refuses to
///   delete a non-socket file, and refuses to start when another live process
///   is already listening on the path. Only stale sockets are unlinked.
/// - The socket file is chmod'ed to `socket_mode` (default 0600) after binding,
///   independent of the process umask.
#[cfg(unix)]
async fn bind_unix_socket(
    path: &Path,
    mode_str: &str,
) -> anyhow::Result<(tokio::net::UnixListener, PathBuf)> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use tokio::net::{UnixListener, UnixStream};

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        if !parent.exists() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("create unix socket parent {}", parent.display()))?;
            let _ =
                tokio::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700)).await;
        }
        if let Ok(meta) = tokio::fs::metadata(parent).await {
            let mode = meta.permissions().mode();
            if mode & 0o022 != 0 {
                tracing::warn!(
                    "unix socket parent {} is writable by group/others (mode {:04o}); \
                     another local user could swap the socket file — consider keeping it under SUPER_ROOT",
                    parent.display(),
                    mode & 0o777
                );
            }
        }
    }

    match tokio::fs::symlink_metadata(path).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(meta) => {
            let ft = meta.file_type();
            if ft.is_symlink() {
                anyhow::bail!(
                    "refusing to bind unix socket {:?}: path is a symlink (possible hijack)",
                    path
                );
            }
            if !ft.is_socket() {
                anyhow::bail!(
                    "refusing to remove non-socket file at unix socket path {:?}",
                    path
                );
            }
            // Connecting to a listening socket succeeds at the kernel level even
            // without an active accept; a stale socket (no listener) is refused.
            match UnixStream::connect(path).await {
                Ok(_) => anyhow::bail!("unix socket {:?} is in use by another process", path),
                Err(e)
                    if e.kind() == std::io::ErrorKind::ConnectionRefused
                        || e.kind() == std::io::ErrorKind::NotFound =>
                {
                    tracing::info!("Removing stale unix socket {:?}", path);
                    tokio::fs::remove_file(path).await?;
                }
                Err(e) => anyhow::bail!(
                    "unix socket {:?} exists but liveness cannot be verified ({e}); \
                     refusing to remove it — remove the stale file manually if it is safe",
                    path
                ),
            }
        }
        Err(e) => anyhow::bail!("cannot inspect unix socket path {:?}: {e}", path),
    }

    let mode = common::parse_socket_mode(mode_str)
        .with_context(|| format!("invalid [server].socket_mode {mode_str:?}"))?;
    let listener =
        UnixListener::bind(path).with_context(|| format!("bind unix socket {:?}", path))?;
    // Enforce the configured mode regardless of the process umask.
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .await
        .with_context(|| format!("chmod unix socket {:?} to {:04o}", path, mode))?;

    tracing::info!(
        "Superd listening on unix socket {} (mode {:04o})",
        path.display(),
        mode
    );
    Ok((listener, path.to_path_buf()))
}

/// Best-effort removal of the socket file on shutdown. Only unlinks a leftover
/// socket — never follows symlinks or deletes other file types.
#[cfg(unix)]
async fn cleanup_unix_socket(path: &Path) {
    use std::os::unix::fs::FileTypeExt;
    let Ok(meta) = tokio::fs::symlink_metadata(path).await else {
        return;
    };
    if meta.file_type().is_socket() {
        let _ = tokio::fs::remove_file(path).await;
    }
}
