//! Plugin → host event bridge.
//!
//! Plugin cdylibs run on their own Tokio runtime and cannot call back into the
//! daemon through the plugin vtable. superd therefore injects a
//! `SuperPluginHostV1` table into each plugin's `init` call; the isolation
//! plugin uses `emit_event` to report `memory_pressure` / `memory_oom_kill`
//! back into the same event pipeline as lifecycle events.

use crate::event_hooks;
use crate::extension::Extension;
use common::ProgramEventRecord;
use common::SystemEvent;
use common::config::EventHookConfig;
use common::plugin_abi::{PLUGIN_API_VERSION, SuperPluginHostV1};
use std::ffi::CStr;
use std::sync::{Arc, OnceLock};
use tokio::sync::mpsc;

/// The daemon-side event pipeline reachable from plugin-emitted events.
struct EventPipeline {
    extension: Arc<dyn Extension>,
    hooks: Vec<EventHookConfig>,
    /// Host Tokio runtime, captured at install time so plugin threads can hand
    /// events over without running on the plugin's own worker runtime.
    runtime: tokio::runtime::Handle,
    /// Persisted event-history writer, so plugin-emitted events (e.g. the
    /// isolation plugin's `memory_pressure` / `memory_oom_kill`) show up in
    /// `super events` and the API, not just in hooks/audit.
    event_tx: mpsc::Sender<ProgramEventRecord>,
}

static PIPELINE: OnceLock<EventPipeline> = OnceLock::new();

/// Register the live event pipeline. Called once from `Manager::new` while the
/// host Tokio runtime is current; later calls are ignored.
pub fn install(
    extension: Arc<dyn Extension>,
    hooks: Vec<EventHookConfig>,
    event_tx: mpsc::Sender<ProgramEventRecord>,
) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        let _ = PIPELINE.set(EventPipeline {
            extension,
            hooks,
            runtime: handle,
            event_tx,
        });
    }
}

/// Map plugin-emitted memory events to event-history rows. Other system
/// events are already recorded by the manager itself and are ignored here to
/// avoid duplicates.
fn history_record(event: &SystemEvent) -> Option<ProgramEventRecord> {
    let now_ms = chrono::Utc::now().timestamp_millis() as u64;
    let (program_id, program_name, event_type, msg) = match event {
        SystemEvent::MemoryPressure {
            program_id,
            program_name,
            usage_bytes,
            limit_bytes,
            ..
        } => (
            *program_id,
            program_name.clone(),
            "memory_pressure",
            format!("Memory pressure: '{program_name}' ({usage_bytes}/{limit_bytes} bytes)"),
        ),
        SystemEvent::MemoryOomKill {
            program_id,
            program_name,
            usage_bytes,
            limit_bytes,
            ..
        } => (
            *program_id,
            program_name.clone(),
            "memory_oom_kill",
            format!("OOM kill: '{program_name}' ({usage_bytes}/{limit_bytes} bytes)"),
        ),
        _ => return None,
    };
    Some(ProgramEventRecord {
        ts: now_ms / 1000,
        ts_ms: now_ms,
        program_id: Some(program_id),
        program_name: Some(program_name),
        event: event_type.to_string(),
        exit_code: None,
        signal: None,
        retry_count: None,
        duration_secs: None,
        msg,
    })
}

/// The host table handed to each plugin's `init` callback.
pub fn host_vtable() -> SuperPluginHostV1 {
    SuperPluginHostV1 {
        api_version: PLUGIN_API_VERSION,
        emit_event: Some(emit_event),
    }
}

/// ABI entry: JSON-encoded `SystemEvent` from a plugin thread.
///
/// The caller runs on the plugin's own Tokio worker, so the event is scheduled
/// onto the host runtime (never blocked on) before dispatch.
unsafe extern "C" fn emit_event(json_ptr: *const std::ffi::c_char) -> i32 {
    let Some(pipeline) = PIPELINE.get() else {
        return 1;
    };
    if json_ptr.is_null() {
        return 1;
    }
    let Ok(json) = (unsafe { CStr::from_ptr(json_ptr) }).to_str() else {
        return 1;
    };
    let Ok(event) = serde_json::from_str::<SystemEvent>(json) else {
        return 1;
    };
    let extension = pipeline.extension.clone();
    let hooks = pipeline.hooks.clone();
    let event_tx = pipeline.event_tx.clone();
    pipeline.runtime.spawn(async move {
        if let Some(record) = history_record(&event) {
            let _ = event_tx.try_send(record);
        }
        event_hooks::emit(&extension, &hooks, event);
    });
    0
}
