//! Optional HTTP hooks exported by plugins (`super_plugin_http_v1`).

pub const HTTP_PLUGIN_API_VERSION: u32 = 3;
pub const HTTP_PLUGIN_SYMBOL: &[u8] = b"super_plugin_http_v1";

/// Initialize plugin HTTP state from JSON: `{ "super_root": "/path/to/install" }`.
pub type HttpInitFn = unsafe extern "C" fn(*const std::ffi::c_char) -> i32;

/// Handle plugin API routes. Returns HTTP status; JSON body in `out` when applicable.
///
/// `ctx_json` is the authenticated user-context JSON (injected by the core auth
/// middleware), or empty when the request is unauthenticated.
pub type HttpApiFn = unsafe extern "C" fn(
    method: *const std::ffi::c_char,
    path: *const std::ffi::c_char,
    body: *const std::ffi::c_char,
    ctx_json: *const std::ffi::c_char,
    out: *mut std::ffi::c_char,
    out_len: usize,
) -> u32;

/// Return a JSON route manifest:
/// `[{"method":"GET","path":"/api/v1/..."}, ...]`
pub type HttpListRoutesFn = unsafe extern "C" fn(*mut std::ffi::c_char, usize) -> u32;

#[repr(C)]
pub struct SuperPluginHttpV1 {
    pub api_version: u32,
    pub init: Option<HttpInitFn>,
    pub handle_api: Option<HttpApiFn>,
    pub list_routes: Option<HttpListRoutesFn>,
}
