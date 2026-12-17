use nix::sys::signal::Signal;
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::oneshot;
use uuid::Uuid;

use common::config::ServerConfig;
use common::{
    BatchProgramRequest, BatchProgramResponse, CreateProgramRequest, HealthResponse, ProgramConfig,
    ProgramInfo, ProgramSummary, StackApplyRequest, UpdateProgramRequest,
};

#[derive(Debug)]
pub enum Command {
    Shutdown {
        reply: oneshot::Sender<()>,
    },
    Reload {
        // Reply carries the affected program summaries (programs created/updated
        // by the reload). Readiness waiting happens outside the actor loop.
        reply: oneshot::Sender<anyhow::Result<Vec<ProgramSummary>>>,
    },

    // Generic batch operation commands
    BatchPrograms {
        request: BatchProgramRequest,
        reply: oneshot::Sender<anyhow::Result<BatchProgramResponse>>,
    },

    // Returns a list of UUIDs
    CreateProgram {
        config: CreateProgramRequest,
        reply: oneshot::Sender<anyhow::Result<Vec<Uuid>>>,
    },

    // Update program configuration
    UpdateProgram {
        id: Uuid,
        request: UpdateProgramRequest,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    StartProgram {
        id: Uuid,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    /// Internal: start a dependency on behalf of a dependent program. Same
    /// spawn path as `StartProgram`, but the target's `autostart` config is
    /// left untouched (a dependency auto-start must not silently persist an
    /// autostart flag the operator never set).
    DependencyStart {
        id: Uuid,
    },
    // Includes force parameter
    StopProgram {
        id: Uuid,
        force: bool,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    RestartProgram {
        id: Uuid,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    RemoveProgram {
        id: Uuid,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    ListPrograms {
        reply: oneshot::Sender<Vec<ProgramSummary>>,
    },
    GetProgram {
        id: Uuid,
        reply: oneshot::Sender<anyhow::Result<ProgramInfo>>,
    },
    GetProgramEvents {
        id: Uuid,
        reply: oneshot::Sender<Vec<common::ProgramEventRecord>>,
    },
    /// Query persisted events with filters (program-scoped or global).
    QueryEvents {
        query: crate::event_db::EventQuery,
        reply: oneshot::Sender<Vec<common::ProgramEventRecord>>,
    },
    /// Retention statistics (optional program, time, and filter scope).
    EventStats {
        program_id: Option<Uuid>,
        from: Option<u64>,
        to: Option<u64>,
        event_type: Option<String>,
        q: Option<String>,
        reply: oneshot::Sender<common::EventStats>,
    },

    // Group operation commands
    StartGroup {
        group: String,
        reply: oneshot::Sender<anyhow::Result<Vec<Uuid>>>,
    },
    StopGroup {
        group: String,
        force: bool,
        reply: oneshot::Sender<anyhow::Result<Vec<Uuid>>>,
    },
    RestartGroup {
        group: String,
        reply: oneshot::Sender<anyhow::Result<Vec<Uuid>>>,
    },

    ProcessExited {
        id: Uuid,
        /// PID of the instance that exited (disambiguates concurrent instances
        /// of the same scheduled task).
        pid: u32,
        code: Option<i32>,
        signal: Option<i32>,
    },
    CheckTimeoutKill {
        id: Uuid,
        target_pid: u32,
    },
    ScheduledRestart {
        id: Uuid,
        retry_count: u32,
    },

    // For HTTP API (GET /health)
    HealthCheck {
        reply: oneshot::Sender<HealthResponse>,
    },

    // Internal health status update (id, is_healthy, optional failure detail)
    InternalHealthUpdate {
        id: Uuid,
        is_healthy: bool,
        failure_detail: Option<String>,
    },

    // Sent by the health probe task after `max_failures` consecutive failures:
    // auto-restart the program (or give up if the retry limit is reached).
    HealthRestart {
        id: Uuid,
        failure_detail: String,
    },

    // Declarative stack deployment
    ApplyStack {
        request: StackApplyRequest,
        reply: oneshot::Sender<anyhow::Result<Vec<String>>>,
    },

    InternalArtifactReady {
        id: Uuid,
        path: PathBuf,
    },
    // Fired by the OTA verification timer: the new version did not become
    // Healthy within `artifact.verify_timeout`; force rollback.
    OtaVerifyTimeout {
        id: Uuid,
    },
    DumpPrograms {
        reply: oneshot::Sender<Vec<ProgramConfig>>,
    },

    // Internal command to break async recursion
    CheckWaitingQueue,

    // Send signal to process
    SignalProgram {
        id: Uuid,
        signal: Signal,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Batch resource metrics update (sent by Monitor)
    InternalMetricsUpdate {
        metrics: HashMap<Uuid, (f32, u64)>,
    },

    // Cron tick
    CronTick,

    // Persistence tick
    PersistTick,

    // Generate Prometheus-format metrics
    GenerateMetrics {
        reply: oneshot::Sender<String>,
    },

    GetSystemStats {
        reply: oneshot::Sender<common::SystemStats>,
    },

    /// Emit a system event (audit alerts) through the normal event pipeline
    /// (event hooks + notify extension).
    EmitEvent {
        event: common::SystemEvent,
    },

    /// Replace the effective runtime config after a Web-managed settings
    /// change (keeps process lifecycle / child logging config in sync without
    /// re-reading `super.toml`).
    ApplyConfig {
        config: Box<ServerConfig>,
        reply: oneshot::Sender<()>,
    },
}
