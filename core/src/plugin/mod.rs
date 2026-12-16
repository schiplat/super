//! Plugin host: optional subscription runtime (license verify + `plugins/*` dlopen).
//!
//! OSS scope: discover plugin libraries, verify signed `[license].key` claims, and
//! bridge the HTTP API ABI. Plugin implementations and subscription signing tools are not in
//! this repository.

mod abi;
mod adapter;
mod host;
pub(crate) mod host_emit;
mod http_host;
mod loader;

pub use abi::{PLUGIN_API_VERSION, PLUGIN_SYMBOL, SuperPluginV1};
pub use host::{
    LicenseOutcome, PluginHost, RETIRED_PLUGIN_IDS, RunMode, enforce_license_degradation_policy,
    log_license_degradation,
};
pub use host_emit::host_vtable;
pub use http_host::attach_http_plugins;
pub use loader::{PluginRuntime, load_authorized_plugins, resolve_plugin_path};
