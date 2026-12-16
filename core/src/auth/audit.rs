//! Operation audit: the authoritative structured stream is
//! `<log_dir>/audit.jsonl` (one JSON object per line). A legacy
//! human-readable `<log_dir>/audit.log` is mirrored for one release so
//! existing tailers keep working.
//!
//! Record shape (schema 1):
//! `{"schema":1,"ts":"<RFC3339 with offset>","event":"…","outcome":"…",
//!   "actor":{…},"ip":"…","ua":"…","request_id":"…","method":"…","path":"…",
//!   "status":200,"detail":"…","sub":"…","email":"…","program":"…"}`
//!
//! `outcome` is one of `success`, `failure`, `denied`, `warning`, `error`,
//! `info`. Every record carries `schema`, `ts` (local time with offset) and
//! `event`; the remaining fields are event-specific and omitted when absent.
//!
//! Writes go through a bounded background queue so a slow disk never becomes
//! an availability lever. `flush()` waits for the queue to drain (used by
//! tests and by callers that need a durable point-in-time barrier).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;

use common::{ProgramConfig, SystemEvent, UserContext};
use serde_json::{Map, Value, json};

/// Version of the JSONL record shape.
pub const SCHEMA_VERSION: u32 = 1;

enum Msg {
    Line {
        json: String,
        legacy: Option<String>,
    },
    Flush(SyncSender<()>),
}

#[derive(Clone)]
pub struct AuditLog {
    tx: SyncSender<Msg>,
}

fn open_append(path: &Path) -> Option<File> {
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => Some(file),
        Err(e) => {
            eprintln!("[audit] open {} failed: {e}", path.display());
            None
        }
    }
}

impl AuditLog {
    /// Start the background writer for `<log_dir>/audit.jsonl` (authoritative)
    /// and `<log_dir>/audit.log` (legacy mirror).
    pub fn new(log_dir: PathBuf) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Msg>(10_240);
        let _ = thread::Builder::new()
            .name("audit-writer".into())
            .spawn(move || {
                if let Err(e) = std::fs::create_dir_all(&log_dir) {
                    eprintln!("[audit] cannot create {}: {e}", log_dir.display());
                    return;
                }
                let jsonl_path = log_dir.join("audit.jsonl");
                let legacy_path = log_dir.join("audit.log");
                let mut jsonl_file = open_append(&jsonl_path);
                let mut legacy_file = open_append(&legacy_path);
                while let Ok(msg) = rx.recv() {
                    match msg {
                        Msg::Line { json, legacy } => {
                            if jsonl_file.is_none() {
                                jsonl_file = open_append(&jsonl_path);
                            }
                            if let Some(file) = jsonl_file.as_mut() {
                                if let Err(e) = writeln!(file, "{json}") {
                                    eprintln!(
                                        "[audit] write {} failed: {e}",
                                        jsonl_path.display()
                                    );
                                    jsonl_file = None;
                                }
                            } else {
                                eprintln!("[audit] open {} failed", jsonl_path.display());
                            }
                            if let Some(line) = legacy {
                                if legacy_file.is_none() {
                                    legacy_file = open_append(&legacy_path);
                                }
                                if let Some(file) = legacy_file.as_mut() {
                                    if let Err(e) = writeln!(file, "{line}") {
                                        eprintln!(
                                            "[audit] write {} failed: {e}",
                                            legacy_path.display()
                                        );
                                        legacy_file = None;
                                    }
                                } else {
                                    eprintln!("[audit] open {} failed", legacy_path.display());
                                }
                            }
                        }
                        Msg::Flush(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            });
        Self { tx }
    }

    /// Enqueue one record. Never blocks; a full queue drops the line with a
    /// stderr trace (P2 makes critical events wait for space instead).
    pub fn log(&self, json: String, legacy: Option<String>) {
        match self.tx.try_send(Msg::Line { json, legacy }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                eprintln!("[audit] buffer full; dropping audit line")
            }
            Err(TrySendError::Disconnected(_)) => {
                eprintln!("[audit] writer stopped; dropping audit line")
            }
        }
    }

    /// Wait until every record enqueued before this call is on disk.
    pub fn flush(&self) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self.tx.send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// Process-wide log installed by `superd` after `bootstrap()`. Tests and
/// library callers without a daemon see a silent no-op.
static GLOBAL: OnceLock<AuditLog> = OnceLock::new();

pub fn install(log: AuditLog) {
    let _ = GLOBAL.set(log);
}

/// Flush the process-wide log, if installed.
pub fn flush() {
    if let Some(log) = GLOBAL.get() {
        log.flush();
    }
}

fn emit(record: Value, legacy: Option<String>) {
    if let Some(log) = GLOBAL.get() {
        log.log(record.to_string(), legacy);
    }
}

/// RFC3339 timestamp with the local UTC offset (e.g. `2026-12-17T10:22:33.123+08:00`).
pub fn now_rfc3339() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
}

/// Wire form of a role (`viewer` / `operator` / `admin`).
pub fn role_str(role: &common::UserRole) -> &'static str {
    match role {
        common::UserRole::Viewer => "viewer",
        common::UserRole::Operator => "operator",
        common::UserRole::Admin => "admin",
    }
}

fn is_read_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "OPTIONS")
}

fn outcome_for_status(status: u16) -> &'static str {
    if status < 400 {
        "success"
    } else if matches!(status, 403 | 429) {
        "denied"
    } else {
        "failure"
    }
}

fn actor_json(user: &UserContext, credential: &str) -> Value {
    json!({
        "id": user.token_id,
        "name": user.name,
        "role": role_str(&user.role),
        "credential": credential,
    })
}

fn base_record(event: &str, outcome: &str) -> Map<String, Value> {
    let mut obj = Map::new();
    obj.insert("schema".into(), json!(SCHEMA_VERSION));
    obj.insert("ts".into(), json!(now_rfc3339()));
    obj.insert("event".into(), json!(event));
    obj.insert("outcome".into(), json!(outcome));
    obj
}

/// One authenticated HTTP request (a mutation, or a sensitive read).
pub struct HttpAudit<'a> {
    pub user: Option<&'a UserContext>,
    pub credential: Option<&'a str>,
    pub method: &'a str,
    pub path: &'a str,
    pub status: u16,
    pub ip: Option<&'a str>,
    pub ua: Option<&'a str>,
    pub request_id: &'a str,
}

/// Build the JSON record and — for non-read methods — the legacy
/// `audit.log` line. Kept pure so tests can assert on the exact shape.
pub fn http_record(rec: &HttpAudit<'_>) -> (Value, Option<String>) {
    let mut obj = base_record("http.request", outcome_for_status(rec.status));
    if let Some(user) = rec.user {
        obj.insert(
            "actor".into(),
            actor_json(user, rec.credential.unwrap_or("-")),
        );
    }
    if let Some(ip) = rec.ip {
        obj.insert("ip".into(), json!(ip));
    }
    if let Some(ua) = rec.ua {
        obj.insert("ua".into(), json!(ua));
    }
    obj.insert("request_id".into(), json!(rec.request_id));
    obj.insert("method".into(), json!(rec.method));
    obj.insert("path".into(), json!(rec.path));
    obj.insert("status".into(), json!(rec.status));
    let legacy = if is_read_method(rec.method) {
        None
    } else {
        Some(http_line(
            rec.user,
            rec.method,
            rec.path,
            rec.status,
            rec.ip.unwrap_or("-"),
        ))
    };
    (Value::Object(obj), legacy)
}

pub fn log_http(rec: HttpAudit<'_>) {
    let (record, legacy) = http_record(&rec);
    emit(record, legacy);
}

/// An authentication/authorization outcome that happens *before* a handler
/// runs: failed credential, RBAC denial, throttle lockout, gate unavailable.
pub struct SecurityAudit<'a> {
    pub event: &'a str,
    pub outcome: &'a str,
    pub user: Option<&'a UserContext>,
    pub credential: Option<&'a str>,
    pub method: &'a str,
    pub path: &'a str,
    pub status: u16,
    pub ip: Option<&'a str>,
    pub ua: Option<&'a str>,
    pub request_id: &'a str,
    pub detail: Option<&'a str>,
}

pub fn security_record(rec: &SecurityAudit<'_>) -> Value {
    let mut obj = base_record(rec.event, rec.outcome);
    if let Some(user) = rec.user {
        obj.insert(
            "actor".into(),
            actor_json(user, rec.credential.unwrap_or("-")),
        );
    } else if let Some(credential) = rec.credential {
        obj.insert("credential".into(), json!(credential));
    }
    if let Some(ip) = rec.ip {
        obj.insert("ip".into(), json!(ip));
    }
    if let Some(ua) = rec.ua {
        obj.insert("ua".into(), json!(ua));
    }
    obj.insert("request_id".into(), json!(rec.request_id));
    obj.insert("method".into(), json!(rec.method));
    obj.insert("path".into(), json!(rec.path));
    obj.insert("status".into(), json!(rec.status));
    if let Some(detail) = rec.detail {
        obj.insert("detail".into(), json!(detail));
    }
    Value::Object(obj)
}

pub fn log_security(rec: SecurityAudit<'_>) {
    emit(security_record(&rec), None);
}

/// Mirror one `auth_events` row (`auth.db`) into the unified JSONL stream.
/// Event name is `auth.<kind>` (e.g. `auth.token_created`, `auth.login_denied`).
pub fn auth_event_record(
    kind: &str,
    sub: Option<&str>,
    email: Option<&str>,
    ip: Option<&str>,
    ua: Option<&str>,
    detail: Option<&str>,
) -> Value {
    let outcome = if kind == "login_denied" {
        "denied"
    } else {
        "success"
    };
    let mut obj = base_record(&format!("auth.{kind}"), outcome);
    if let Some(sub) = sub {
        obj.insert("sub".into(), json!(sub));
    }
    if let Some(email) = email {
        obj.insert("email".into(), json!(email));
    }
    if let Some(ip) = ip {
        obj.insert("ip".into(), json!(ip));
    }
    if let Some(ua) = ua {
        obj.insert("ua".into(), json!(ua));
    }
    if let Some(detail) = detail {
        obj.insert("detail".into(), json!(detail));
    }
    Value::Object(obj)
}

pub fn log_auth_event(
    kind: &str,
    sub: Option<&str>,
    email: Option<&str>,
    ip: Option<&str>,
    ua: Option<&str>,
    detail: Option<&str>,
) {
    emit(
        auth_event_record(kind, sub, email, ip, ua, detail),
        None,
    );
}

/// System lifecycle event → structured record (`system.*`) plus its legacy
/// `[SYSTEM] …` line.
pub fn system_record(event: &SystemEvent) -> (Value, String) {
    let (name, program, outcome, detail) = match event {
        SystemEvent::ProcessStarted {
            program_name, pid, ..
        } => (
            "system.process_started",
            Some(program_name.as_str()),
            "info",
            format!("Process '{program_name}' started (pid {pid})."),
        ),
        SystemEvent::ProcessFatal {
            program_name, msg, ..
        } => (
            "system.process_fatal",
            Some(program_name.as_str()),
            "error",
            format!("FATAL: '{program_name}' - {msg}"),
        ),
        SystemEvent::ProcessBackoff {
            program_name,
            retry_count,
            ..
        } => (
            "system.process_backoff",
            Some(program_name.as_str()),
            "warning",
            format!("Retry: '{program_name}' ({retry_count})"),
        ),
        SystemEvent::ProcessRecovered {
            program_name,
            uptime_sec,
            ..
        } => (
            "system.process_recovered",
            Some(program_name.as_str()),
            "info",
            format!("Recovered: '{program_name}' (up {uptime_sec}s)"),
        ),
        SystemEvent::SystemStartup { hostname } => (
            "system.startup",
            None,
            "info",
            format!("Superd boot: {hostname}"),
        ),
        SystemEvent::SystemShutdown => (
            "system.shutdown",
            None,
            "info",
            "Superd is shutting down".to_string(),
        ),
        SystemEvent::MemoryPressure {
            program_name,
            usage_bytes,
            limit_bytes,
            ..
        } => (
            "system.memory_pressure",
            Some(program_name.as_str()),
            "warning",
            format!("Memory pressure: '{program_name}' ({usage_bytes}/{limit_bytes} bytes)"),
        ),
        SystemEvent::MemoryOomKill {
            program_name,
            usage_bytes,
            limit_bytes,
            ..
        } => (
            "system.memory_oom_kill",
            Some(program_name.as_str()),
            "error",
            format!("OOM kill: '{program_name}' ({usage_bytes}/{limit_bytes} bytes)"),
        ),
        SystemEvent::HealthRestart {
            program_name,
            retry_count,
            msg,
            ..
        } => (
            "system.health_restart",
            Some(program_name.as_str()),
            "warning",
            format!("Health restart: '{program_name}' (restart #{retry_count}) — {msg}"),
        ),
    };
    let mut obj = base_record(name, outcome);
    if let Some(program) = program {
        obj.insert("program".into(), json!(program));
    }
    obj.insert("detail".into(), json!(detail));
    (Value::Object(obj), system_event_line(event))
}

pub fn log_system_event(event: &SystemEvent) {
    let (record, legacy) = system_record(event);
    emit(record, Some(legacy));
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

/// System lifecycle event line (legacy `audit.log` format).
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

#[cfg(test)]
mod tests {
    use super::*;
    use common::{UserContext, UserRole};
    use uuid::Uuid;

    fn user() -> UserContext {
        UserContext {
            token_id: "tok-1".into(),
            name: "alice".into(),
            role: UserRole::Operator,
        }
    }

    #[test]
    fn http_record_is_structured_jsonl_with_legacy_mirror() {
        let rec = HttpAudit {
            user: Some(&user()),
            credential: Some("token"),
            method: "POST",
            path: "/api/v1/programs/x/start",
            status: 200,
            ip: Some("10.0.0.1"),
            ua: Some("curl/8"),
            request_id: "req-1",
        };
        let (record, legacy) = http_record(&rec);
        assert_eq!(record["schema"], 1);
        assert_eq!(record["event"], "http.request");
        assert_eq!(record["outcome"], "success");
        assert_eq!(record["actor"]["id"], "tok-1");
        assert_eq!(record["actor"]["name"], "alice");
        assert_eq!(record["actor"]["role"], "operator");
        assert_eq!(record["actor"]["credential"], "token");
        assert_eq!(record["method"], "POST");
        assert_eq!(record["path"], "/api/v1/programs/x/start");
        assert_eq!(record["status"], 200);
        assert_eq!(record["ip"], "10.0.0.1");
        assert_eq!(record["ua"], "curl/8");
        assert_eq!(record["request_id"], "req-1");
        assert!(record["ts"].as_str().unwrap().contains('T'));
        let legacy = legacy.expect("mutations keep the legacy audit.log line");
        assert!(legacy.contains("User=[alice (Operator)]"));
        assert!(legacy.contains("Action=POST"));
        assert!(legacy.contains("Status=200"));
    }

    #[test]
    fn read_methods_have_no_legacy_line_and_denied_outcome() {
        let rec = HttpAudit {
            user: Some(&user()),
            credential: Some("sso"),
            method: "GET",
            path: "/api/v1/auth/tokens",
            status: 403,
            ip: None,
            ua: None,
            request_id: "req-2",
        };
        let (record, legacy) = http_record(&rec);
        assert_eq!(record["outcome"], "denied");
        assert!(legacy.is_none());
    }

    #[test]
    fn security_record_carries_outcome_and_detail() {
        let rec = SecurityAudit {
            event: "auth.denied",
            outcome: "denied",
            user: Some(&user()),
            credential: Some("token"),
            method: "DELETE",
            path: "/api/v1/auth/tokens/abc",
            status: 403,
            ip: Some("10.0.0.1"),
            ua: None,
            request_id: "req-3",
            detail: Some("role is not allowed to perform that action"),
        };
        let record = security_record(&rec);
        assert_eq!(record["event"], "auth.denied");
        assert_eq!(record["outcome"], "denied");
        assert_eq!(record["actor"]["name"], "alice");
        assert_eq!(record["status"], 403);
        assert_eq!(record["detail"], "role is not allowed to perform that action");
    }

    #[test]
    fn auth_event_record_maps_kind_and_outcome() {
        let record = auth_event_record(
            "login_denied",
            Some("sub-1"),
            Some("bob@example.com"),
            Some("10.0.0.2"),
            Some("Mozilla/5.0"),
            Some("no role rule matched"),
        );
        assert_eq!(record["event"], "auth.login_denied");
        assert_eq!(record["outcome"], "denied");
        assert_eq!(record["sub"], "sub-1");
        assert_eq!(record["email"], "bob@example.com");
        assert_eq!(record["detail"], "no role rule matched");

        let created = auth_event_record("token_created", None, None, None, None, Some("x"));
        assert_eq!(created["event"], "auth.token_created");
        assert_eq!(created["outcome"], "success");
    }

    #[test]
    fn system_event_is_structured_and_keeps_legacy_line() {
        let event = SystemEvent::ProcessFatal {
            program_id: Uuid::new_v4(),
            program_name: "demo".into(),
            pid: Some(42),
            uptime_secs: 1,
            exit_code: Some(1),
            signal: None,
            msg: "boom".into(),
            log_tail: None,
        };
        let (record, legacy) = system_record(&event);
        assert_eq!(record["event"], "system.process_fatal");
        assert_eq!(record["outcome"], "error");
        assert_eq!(record["program"], "demo");
        assert!(record["detail"].as_str().unwrap().contains("boom"));
        assert!(legacy.contains("[SYSTEM]"));
        assert!(legacy.contains("FATAL"));
    }

    #[test]
    fn writer_dual_writes_and_flushes() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(dir.path().to_path_buf());
        let rec = HttpAudit {
            user: Some(&user()),
            credential: Some("secret"),
            method: "POST",
            path: "/api/v1/stack",
            status: 200,
            ip: Some("127.0.0.1"),
            ua: None,
            request_id: "req-4",
        };
        let (record, legacy) = http_record(&rec);
        log.log(record.to_string(), legacy);
        log.flush();

        let jsonl = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
        let line = jsonl.lines().next().expect("one jsonl record");
        let parsed: Value = serde_json::from_str(line).unwrap();
        assert_eq!(parsed["event"], "http.request");
        assert_eq!(parsed["request_id"], "req-4");

        let legacy = std::fs::read_to_string(dir.path().join("audit.log")).unwrap();
        assert!(legacy.contains("Action=POST"));
        assert!(legacy.contains("Path=/api/v1/stack"));
    }
}
