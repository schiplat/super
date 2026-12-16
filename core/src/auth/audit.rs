//! Operation audit log (`logs/audit.log`).
//!
//! OSS core writes it directly: every authenticated API mutation (non-GET) is
//! recorded after the response is computed, plus system lifecycle lines so the
//! file is a complete timeline. Writes are best-effort on a bounded background
//! queue — a slow disk must never become an availability lever for the API.

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;

use common::{ProgramConfig, SystemEvent, UserContext};

#[derive(Clone)]
pub struct AuditLog {
    tx: SyncSender<String>,
}

impl AuditLog {
    /// Start the background writer for `<log_dir>/audit.log`.
    pub fn new(log_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::sync_channel::<String>(10_240);
        let _ = thread::Builder::new()
            .name("audit-writer".into())
            .spawn(move || {
                let path = log_dir.join("audit.log");
                if let Err(e) = std::fs::create_dir_all(&log_dir) {
                    eprintln!("[audit] cannot create {}: {e}", log_dir.display());
                    return;
                }
                while let Ok(line) = rx.recv() {
                    match std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                    {
                        Ok(mut file) => {
                            if let Err(e) = writeln!(file, "{line}") {
                                eprintln!("[audit] write {} failed: {e}", path.display());
                            }
                        }
                        Err(e) => eprintln!("[audit] open {} failed: {e}", path.display()),
                    }
                }
            });
        Self { tx }
    }

    pub fn log(&self, line: String) {
        match self.tx.try_send(line) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                eprintln!("[audit] buffer full; dropping audit line")
            }
            Err(TrySendError::Disconnected(_)) => {
                eprintln!("[audit] writer stopped; dropping audit line")
            }
        }
    }
}

/// Process-wide log installed by `superd` after `bootstrap()`. Tests and
/// library callers without a daemon see a silent no-op.
static GLOBAL: OnceLock<AuditLog> = OnceLock::new();

pub fn install(log: AuditLog) {
    let _ = GLOBAL.set(log);
}

pub fn log_line(line: String) {
    if let Some(log) = GLOBAL.get() {
        log.log(line);
    }
}

/// One HTTP mutation line, mirroring the historical plugin format:
/// `[TIME] IP=… User=[name (Role)] Action=METHOD Path=URI Status=CODE`.
pub fn http_line(
    user: Option<&UserContext>,
    method: &str,
    path: &str,
    status: u16,
    client_ip: &str,
) -> String {
    let user = match user {
        Some(ctx) => format!("{} ({:?})", ctx.name, ctx.role),
        None => "Unknown".to_string(),
    };
    let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    format!("[{time}] IP={client_ip} User=[{user}] Action={method} Path={path} Status={status}")
}

/// System lifecycle event line.
pub fn system_event_line(event: &SystemEvent) -> String {
    match event {
        SystemEvent::ProcessStarted { program_name, .. } => {
            format!("[SYSTEM] Process '{program_name}' started.")
        }
        SystemEvent::ProcessFatal {
            program_name, msg, ..
        } => {
            format!("[SYSTEM] 🚨 FATAL: '{program_name}' - {msg}")
        }
        SystemEvent::ProcessBackoff {
            program_name,
            retry_count,
            ..
        } => format!("[SYSTEM] Retry: '{program_name}' ({retry_count}/...)"),
        SystemEvent::ProcessRecovered {
            program_name,
            uptime_sec,
            ..
        } => format!("[SYSTEM] 💚 Recovered: '{program_name}' (up {uptime_sec}s)"),
        SystemEvent::SystemStartup { hostname } => {
            format!("[SYSTEM] Superd Boot: {hostname}")
        }
        SystemEvent::SystemShutdown => "[SYSTEM] 🛑 Superd is shutting down...".to_string(),
        SystemEvent::MemoryPressure { program_name, .. } => {
            format!("[SYSTEM] ⚠️ Memory pressure: '{program_name}' approaching limit")
        }
        SystemEvent::MemoryOomKill { program_name, .. } => {
            format!("[SYSTEM] 💥 OOM kill: '{program_name}' exceeded memory limit")
        }
        SystemEvent::HealthRestart {
            program_name,
            retry_count,
            msg,
            ..
        } => {
            format!("[SYSTEM] 🔄 Health restart: '{program_name}' (restart #{retry_count}) — {msg}")
        }
    }
}

pub fn after_stop_line(config: &ProgramConfig) -> String {
    format!("[SYSTEM] Process '{}' stopped/cleaned.", config.name)
}
