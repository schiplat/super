//! `http_host` fail-closed tests (kept out of http_host.rs).
//!
//! Pinned contract: every abnormal plugin answer (invalid HTTP status,
//! oversized response, hung handler) must fail closed — 4xx/5xx, never a
//! truncated or silently wrong response. Auth/RBAC/audit are core-owned now,
//! so the plugin ABI only exposes `init` / `handle_api` / `list_routes`.

use super::*;

/// Plugin reports an out-of-range HTTP status (e.g. 0): `from_u16` rejects it
/// and the host must surface 500 instead of passing a bogus status through.
#[tokio::test]
async fn api_response_maps_invalid_status_to_500() {
    let resp = api_response(0, String::new());
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

// ---- bounded FFI (timeout) fail-closed tests ----

/// RAII guard restoring the test-only timeout override, so a panicking
/// assertion cannot leak a short timeout into other tests.
struct TimeoutOverride;

impl TimeoutOverride {
    fn ms(ms: u64) -> Self {
        FFI_TIMEOUT_MS_OVERRIDE.store(ms, Ordering::SeqCst);
        Self
    }
}

impl Drop for TimeoutOverride {
    fn drop(&mut self) {
        FFI_TIMEOUT_MS_OVERRIDE.store(0, Ordering::SeqCst);
    }
}

/// A hung `handle_api` must surface as 504 from the dispatch handler.
#[tokio::test]
async fn api_timeout_maps_to_504() {
    unsafe extern "C" fn fake_handle_api_hangs(
        _method: *const std::ffi::c_char,
        _path: *const std::ffi::c_char,
        _body: *const std::ffi::c_char,
        _ctx_json: *const std::ffi::c_char,
        _out: *mut std::ffi::c_char,
        _out_len: usize,
    ) -> u32 {
        std::thread::sleep(std::time::Duration::from_secs(5));
        200
    }
    let _guard = TimeoutOverride::ms(30);
    let handle = Arc::new(HttpPluginHandle {
        init: None,
        handle_api: fake_handle_api_hangs,
    });
    // Timeout is signalled as `None` (the dispatch handler maps it to 504).
    assert!(
        handle.call_api("GET", "/probe", "", "").await.is_none(),
        "hung handle_api must surface as None (timeout)"
    );
}

/// A `handle_api` that fills the whole buffer without a NUL violated the ABI
/// (the response did not fit): the host must surface it as `BufferExhausted`
/// instead of silently returning a truncated response body.
#[tokio::test]
async fn api_response_without_nul_surfaces_buffer_exhausted() {
    unsafe extern "C" fn fake_handle_api_fills_buffer(
        _method: *const std::ffi::c_char,
        _path: *const std::ffi::c_char,
        _body: *const std::ffi::c_char,
        _ctx_json: *const std::ffi::c_char,
        out: *mut std::ffi::c_char,
        out_len: usize,
    ) -> u32 {
        // SAFETY: the host always passes a valid writable buffer of out_len bytes.
        unsafe {
            std::ptr::write_bytes(out.cast::<u8>(), b'x', out_len);
        }
        200
    }
    let handle = Arc::new(HttpPluginHandle {
        init: None,
        handle_api: fake_handle_api_fills_buffer,
    });
    match handle.call_api("GET", "/probe", "", "").await {
        Some(ApiCallOutcome::BufferExhausted) => {}
        other => panic!("expected BufferExhausted, got {:?}", other.is_some()),
    }
}

/// Sanity: a plugin handler answering normally returns its status and body.
#[tokio::test]
async fn api_answered_returns_status_and_body() {
    unsafe extern "C" fn fake_handle_api_ok(
        _method: *const std::ffi::c_char,
        _path: *const std::ffi::c_char,
        _body: *const std::ffi::c_char,
        _ctx_json: *const std::ffi::c_char,
        out: *mut std::ffi::c_char,
        out_len: usize,
    ) -> u32 {
        let body = b"{\"ok\":true}";
        if out_len <= body.len() {
            return 500;
        }
        // SAFETY: out is valid for out_len bytes (host contract).
        unsafe {
            std::ptr::copy_nonoverlapping(body.as_ptr(), out.cast(), body.len());
            *out.add(body.len()) = 0;
        }
        200
    }
    let handle = Arc::new(HttpPluginHandle {
        init: None,
        handle_api: fake_handle_api_ok,
    });
    match handle.call_api("GET", "/probe", "", "").await {
        Some(ApiCallOutcome::Answered { status, body }) => {
            assert_eq!(status, 200);
            assert_eq!(body, "{\"ok\":true}");
        }
        _ => panic!("expected an answered call"),
    }
}
