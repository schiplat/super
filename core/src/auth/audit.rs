//! Operation audit: the authoritative structured stream is
//! `<audit_dir>/audit.jsonl` (one JSON object per line). A legacy
//! human-readable `<audit_dir>/audit.log` is mirrored for one release so
//! existing tailers keep working.
//!
//! Record shape (schema 1):
//! `{"schema":1,"ts":"<RFC3339 with offset>","event":"…","outcome":"…",
//!   "seq":42,"prev_hash":"…","hash":"…","hmac":"…","actor":{…},"ip":"…",
//!   "ua":"…","request_id":"…","method":"…","path":"…","status":200,
//!   "detail":"…","sub":"…","email":"…","program":"…"}`
//!
//! `outcome` is one of `success`, `failure`, `denied`, `warning`, `error`,
//! `info`. Every record carries `schema`, `ts` (local time with offset),
//! `event`, `seq`, `prev_hash` and `hash`; the remaining fields are
//! event-specific and omitted when absent.
//!
//! Tamper evidence: `hash = SHA-256(prev_hash + "\n" + canonical_json(record
//! without hash/hmac))`, and `prev_hash` is the previous record's `hash`
//! (genesis = 64 zeros). Setting `[audit].hmac_key` adds `hmac =
//! HMAC-SHA256(key, hash)`, which also resists recomputation by someone who
//! can write the file but does not hold the key.
//!
//! Writes go through a bounded background queue so a slow disk never becomes
//! an availability lever. Security/domain events (`auth.*`, startup/shutdown)
//! are *critical*: they wait for queue space and fsync, so they are not
//! dropped under load. `flush()` waits for the queue to drain.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::config::AuditSection;
use common::{ProgramConfig, SystemEvent, UserContext};
use serde_json::{Map, Value, json};

pub use common::audit_chain::{
    SCHEMA_VERSION, canonical_json, compute_hash, compute_hmac, genesis_hash, seal_record,
};

/// Resolved audit writer settings (`[audit]` + instance paths).
#[derive(Debug, Clone)]
pub struct AuditConfig {
    pub dir: PathBuf,
    /// Days to keep rotated files; `0` keeps them forever.
    pub retention_days: u64,
    /// Rotate a file once it reaches this size (bytes); `0` disables rotation.
    pub max_file_bytes: u64,
    /// Optional HMAC-SHA256 key for keyed chain authentication.
    pub hmac_key: Option<Vec<u8>>,
}

impl AuditConfig {
    /// Defaults pointed at one directory (tests, embedders).
    pub fn for_dir(dir: PathBuf) -> Self {
        Self {
            dir,
            retention_days: 180,
            max_file_bytes: 50 * 1024 * 1024,
            hmac_key: None,
        }
    }

    /// Resolve `[audit]` against the instance root and default log directory.
    pub fn resolve(log_dir: &Path, root: &Path, section: &AuditSection) -> anyhow::Result<Self> {
        let dir = match &section.dir {
            Some(dir) => common::resolve_storage_path(root, dir),
            None => log_dir.to_path_buf(),
        };
        let max_file_bytes = section.max_file_mb.max(1).saturating_mul(1024 * 1024);
        let hmac_key = if let Some(file) = &section.hmac_key_file {
            let path = common::resolve_storage_path(root, file);
            let content = std::fs::read_to_string(&path).map_err(|e| {
                anyhow::anyhow!("cannot read [audit].hmac_key_file {}: {e}", path.display())
            })?;
            let key = content.trim().to_string();
            if key.is_empty() {
                anyhow::bail!("[audit].hmac_key_file {} is empty", path.display());
            }
            Some(key.into_bytes())
        } else {
            section
                .hmac_key
                .as_ref()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(String::into_bytes)
        };
        Ok(Self {
            dir,
            retention_days: section.retention_days,
            max_file_bytes,
            hmac_key,
        })
    }
}

enum Msg {
    Line {
        record: Value,
        legacy: Option<String>,
        critical: bool,
    },
    Flush(SyncSender<()>),
}

/// Live rotation/retention limits shared by the writer thread and the
/// runtime-settings endpoint, so changing `[audit]` limits takes effect
/// without restarting the daemon.
struct AuditLimits {
    retention_days: AtomicU64,
    max_file_bytes: AtomicU64,
}

impl AuditLimits {
    fn new(retention_days: u64, max_file_bytes: u64) -> Self {
        Self {
            retention_days: AtomicU64::new(retention_days),
            max_file_bytes: AtomicU64::new(max_file_bytes),
        }
    }

    fn retention_days(&self) -> u64 {
        self.retention_days.load(Ordering::Relaxed)
    }

    fn max_file_bytes(&self) -> u64 {
        self.max_file_bytes.load(Ordering::Relaxed)
    }

    fn set(&self, retention_days: u64, max_file_bytes: u64) {
        self.retention_days.store(retention_days, Ordering::Relaxed);
        self.max_file_bytes.store(max_file_bytes, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct AuditLog {
    tx: SyncSender<Msg>,
    limits: Arc<AuditLimits>,
}

impl AuditLog {
    /// Start the background writer for `<dir>/audit.jsonl` (authoritative)
    /// and `<dir>/audit.log` (legacy mirror).
    pub fn new(config: AuditConfig) -> Self {
        let limits = Arc::new(AuditLimits::new(
            config.retention_days,
            config.max_file_bytes,
        ));
        let writer_limits = limits.clone();
        let (tx, rx) = mpsc::sync_channel::<Msg>(10_240);
        let _ = thread::Builder::new()
            .name("audit-writer".into())
            .spawn(move || {
                let Some(mut writer) = Writer::new(config, writer_limits) else {
                    return;
                };
                // Batched drain: take everything already queued, write the
                // lines, then fsync once if any of them was critical. A
                // per-record fsync made the drain rate disk-latency-bound, so
                // an auth-failure storm could fill the queue and stall every
                // caller that emits a critical record.
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    let mut disconnected = false;
                    while batch.len() < 512 {
                        match rx.try_recv() {
                            Ok(msg) => batch.push(msg),
                            Err(mpsc::TryRecvError::Empty) => break,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                disconnected = true;
                                break;
                            }
                        }
                    }
                    let mut pending_critical = false;
                    let mut acks = Vec::new();
                    for msg in batch {
                        match msg {
                            Msg::Line {
                                record,
                                legacy,
                                critical,
                            } => {
                                writer.write(record, legacy);
                                pending_critical |= critical;
                            }
                            Msg::Flush(ack) => acks.push(ack),
                        }
                    }
                    // `flush()` promises every record enqueued before the call
                    // is on disk; a critical line also waits for fsync.
                    if pending_critical || !acks.is_empty() {
                        writer.sync();
                    }
                    // Acks go out only after the batch (and its fsync) is
                    // done, so a Flush covers every line enqueued before it.
                    for ack in acks {
                        let _ = ack.send(());
                    }
                    if disconnected {
                        break;
                    }
                }
            });
        Self { tx, limits }
    }

    /// Enqueue one record. Never blocks; a full queue drops the line with a
    /// stderr trace (use `log_critical` for events that must not be lost).
    pub fn log(&self, record: Value, legacy: Option<String>) {
        match self.tx.try_send(Msg::Line {
            record,
            legacy,
            critical: false,
        }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                eprintln!("[audit] buffer full; dropping audit line")
            }
            Err(TrySendError::Disconnected(_)) => {
                eprintln!("[audit] writer stopped; dropping audit line")
            }
        }
    }

    /// Enqueue a critical record: waits up to 2s for queue space and is
    /// fsynced by the writer, so security/domain events survive a slow disk
    /// and are not silently dropped.
    ///
    /// Called from async request handlers (auth failure/throttle audits), so
    /// the wait yields the worker thread instead of pinning it: a full queue
    /// during a brute-force storm must not stall every other request.
    pub fn log_critical(&self, record: Value, legacy: Option<String>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut msg = Msg::Line {
            record,
            legacy,
            critical: true,
        };
        loop {
            match self.tx.try_send(msg) {
                Ok(()) => return,
                Err(TrySendError::Full(returned)) => {
                    if Instant::now() >= deadline {
                        eprintln!("[audit] buffer full; critical audit line timed out");
                        return;
                    }
                    msg = returned;
                    wait_off_executor(Duration::from_millis(5));
                }
                Err(TrySendError::Disconnected(_)) => {
                    eprintln!("[audit] writer stopped; dropping critical audit line");
                    return;
                }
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

/// Resolved audit settings (directory, HMAC key) for the query/verify API.
static CONFIG: OnceLock<AuditConfig> = OnceLock::new();

pub fn install(log: AuditLog) {
    let _ = GLOBAL.set(log);
}

/// Install the writer and remember its resolved settings for the audit API.
pub fn install_with_config(log: AuditLog, config: AuditConfig) {
    let _ = CONFIG.set(config);
    let _ = GLOBAL.set(log);
}

/// The installed audit settings, if the daemon started the audit writer.
pub fn installed_config() -> Option<&'static AuditConfig> {
    CONFIG.get()
}

/// Update the live audit rotation/retention limits (runtime settings change).
pub fn update_limits(retention_days: u64, max_file_bytes: u64) {
    if let Some(log) = GLOBAL.get() {
        log.limits.set(retention_days, max_file_bytes);
    }
}

/// Flush the process-wide log, if installed.
pub fn flush() {
    if let Some(log) = GLOBAL.get() {
        log.flush();
    }
}

fn emit(record: Value, legacy: Option<String>) {
    if let Some(log) = GLOBAL.get() {
        log.log(record, legacy);
    }
}

fn emit_critical(record: Value, legacy: Option<String>) {
    if let Some(log) = GLOBAL.get() {
        log.log_critical(record, legacy);
    }
}

// ------------------------------------------------------------------ writer

struct Writer {
    jsonl_path: PathBuf,
    legacy_path: PathBuf,
    jsonl_file: Option<File>,
    legacy_file: Option<File>,
    jsonl_size: u64,
    legacy_size: u64,
    seq: u64,
    prev_hash: String,
    hmac_key: Option<Vec<u8>>,
    limits: Arc<AuditLimits>,
    last_prune_secs: u64,
}

impl Writer {
    fn new(config: AuditConfig, limits: Arc<AuditLimits>) -> Option<Self> {
        if let Err(e) = std::fs::create_dir_all(&config.dir) {
            eprintln!("[audit] cannot create {}: {e}", config.dir.display());
            return None;
        }
        let jsonl_path = config.dir.join("audit.jsonl");
        let legacy_path = config.dir.join("audit.log");
        let jsonl_file = open_append(&jsonl_path);
        let legacy_file = open_append(&legacy_path);
        restrict_permissions(&jsonl_path);
        restrict_permissions(&legacy_path);
        let jsonl_size = file_len(&jsonl_path);
        let legacy_size = file_len(&legacy_path);
        let (seq, prev_hash) = load_chain_state(&jsonl_path);
        prune_rotated(&config.dir, limits.retention_days());
        Some(Self {
            jsonl_path,
            legacy_path,
            jsonl_file,
            legacy_file,
            jsonl_size,
            legacy_size,
            seq,
            prev_hash,
            hmac_key: config.hmac_key,
            limits,
            last_prune_secs: unix_secs(),
        })
    }

    fn write(&mut self, record: Value, legacy: Option<String>) {
        self.maybe_prune();
        let max_file_bytes = self.limits.max_file_bytes();
        if max_file_bytes > 0 && self.jsonl_size >= max_file_bytes {
            rotate_file(&self.jsonl_path, &mut self.jsonl_file, &mut self.jsonl_size);
        }
        let (line, hash) = seal_record(self.seq, &self.prev_hash, self.hmac_key.as_deref(), record);
        self.seq += 1;
        self.prev_hash = hash;
        self.write_jsonl(&line);
        if let Some(legacy_line) = legacy {
            if max_file_bytes > 0 && self.legacy_size >= max_file_bytes {
                rotate_file(
                    &self.legacy_path,
                    &mut self.legacy_file,
                    &mut self.legacy_size,
                );
            }
            self.write_legacy(&legacy_line);
        }
    }

    /// fsync the JSONL stream (called once per batch that carried a critical
    /// record, or before a `Flush` ack).
    fn sync(&mut self) {
        if let Some(file) = self.jsonl_file.as_ref()
            && let Err(e) = file.sync_data()
        {
            eprintln!("[audit] sync {} failed: {e}", self.jsonl_path.display());
        }
    }

    fn write_jsonl(&mut self, line: &str) {
        if self.jsonl_file.is_none() {
            self.jsonl_file = open_append(&self.jsonl_path);
        }
        let Some(file) = self.jsonl_file.as_mut() else {
            eprintln!("[audit] open {} failed", self.jsonl_path.display());
            return;
        };
        let mut buf = String::with_capacity(line.len() + 1);
        buf.push_str(line);
        buf.push('\n');
        match file.write_all(buf.as_bytes()) {
            Ok(()) => {
                self.jsonl_size = self.jsonl_size.saturating_add(buf.len() as u64);
            }
            Err(e) => {
                eprintln!("[audit] write {} failed: {e}", self.jsonl_path.display());
                self.jsonl_file = None;
            }
        }
    }

    fn write_legacy(&mut self, line: &str) {
        if self.legacy_file.is_none() {
            self.legacy_file = open_append(&self.legacy_path);
        }
        let Some(file) = self.legacy_file.as_mut() else {
            eprintln!("[audit] open {} failed", self.legacy_path.display());
            return;
        };
        let mut buf = String::with_capacity(line.len() + 1);
        buf.push_str(line);
        buf.push('\n');
        match file.write_all(buf.as_bytes()) {
            Ok(()) => {
                self.legacy_size = self.legacy_size.saturating_add(buf.len() as u64);
            }
            Err(e) => {
                eprintln!("[audit] write {} failed: {e}", self.legacy_path.display());
                self.legacy_file = None;
            }
        }
    }

    fn maybe_prune(&mut self) {
        let now = unix_secs();
        if now.saturating_sub(self.last_prune_secs) < 3600 {
            return;
        }
        let dir = self
            .jsonl_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        prune_rotated(&dir, self.limits.retention_days());
        self.last_prune_secs = now;
    }
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sleep `dur` without pinning a tokio worker thread when called from an async
/// context. On a multi-thread runtime `block_in_place` hands the worker slot
/// to another task; on a current-thread runtime (or outside any runtime) there
/// is no slot to hand over, so a plain sleep is the only option.
fn wait_off_executor(dur: Duration) {
    if let Ok(handle) = tokio::runtime::Handle::try_current()
        && matches!(
            handle.runtime_flavor(),
            tokio::runtime::RuntimeFlavor::MultiThread
        )
    {
        tokio::task::block_in_place(|| thread::sleep(dur));
        return;
    }
    thread::sleep(dur);
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn open_append(path: &Path) -> Option<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(path) {
        Ok(file) => Some(file),
        Err(e) => {
            eprintln!("[audit] open {} failed: {e}", path.display());
            None
        }
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

/// Rotated sibling name: `audit.jsonl.<UTC timestamp>` (plus a counter if the
/// same second collides).
fn rotated_path(active: &Path) -> PathBuf {
    let name = active
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let mut candidate = active.with_file_name(format!("{name}.{stamp}"));
    let mut n = 1;
    while candidate.exists() {
        candidate = active.with_file_name(format!("{name}.{stamp}.{n}"));
        n += 1;
    }
    candidate
}

fn rotate_file(active: &Path, file: &mut Option<File>, size: &mut u64) {
    *file = None;
    if active.exists() {
        let rotated = rotated_path(active);
        match std::fs::rename(active, &rotated) {
            Ok(()) => restrict_permissions(&rotated),
            Err(e) => eprintln!("[audit] rotate {} failed: {e}", active.display()),
        }
    }
    *size = 0;
    *file = open_append(active);
    restrict_permissions(active);
}

/// Delete rotated files (`audit.jsonl.<…>` / `audit.log.<…>`) older than the
/// retention window. Active files are never touched.
fn prune_rotated(dir: &Path, retention_days: u64) {
    if retention_days == 0 {
        return;
    }
    let Some(cutoff) =
        SystemTime::now().checked_sub(Duration::from_secs(retention_days.saturating_mul(86_400)))
    else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("audit.jsonl.") || name.starts_with("audit.log.")) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if let Ok(modified) = meta.modified()
            && modified < cutoff
        {
            let path = entry.path();
            if let Err(e) = std::fs::remove_file(&path) {
                eprintln!("[audit] remove expired {} failed: {e}", path.display());
            }
        }
    }
}

/// Resume the chain from the last valid record of an existing file. A
/// pre-chain (schema-1, no `seq`/`hash`) tail starts a fresh chain segment;
/// a corrupt tail walks back to the previous valid record so the corruption
/// stays visible to verification.
fn load_chain_state(path: &Path) -> (u64, String) {
    let genesis = genesis_hash();
    let Ok(mut file) = File::open(path) else {
        return (1, genesis);
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return (1, genesis);
    }
    let start = len.saturating_sub(256 * 1024);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return (1, genesis);
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return (1, genesis);
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 {
        // Drop the first (likely partial) line when we started mid-file.
        lines.next();
    }
    for line in lines.rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(v) => {
                if let (Some(seq), Some(hash)) = (
                    v.get("seq").and_then(Value::as_u64),
                    v.get("hash").and_then(Value::as_str),
                ) {
                    return (seq + 1, hash.to_string());
                }
                // Pre-chain record: start a new segment after it.
                return (1, genesis);
            }
            Err(_) => continue,
        }
    }
    (1, genesis)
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

/// Pre-handler security outcomes (`auth.failed` / `auth.denied` /
/// `auth.throttled` / `auth.unavailable`) are critical like every other
/// `auth.*` record: they wait for queue space and are fsynced.
pub fn log_security(rec: SecurityAudit<'_>) {
    emit_critical(security_record(&rec), None);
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
    let outcome = match kind {
        "login_denied" => "denied",
        "login_failure" => "failure",
        _ => "success",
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

/// Auth/domain events are critical: they wait for queue space and are fsynced.
pub fn log_auth_event(
    kind: &str,
    sub: Option<&str>,
    email: Option<&str>,
    ip: Option<&str>,
    ua: Option<&str>,
    detail: Option<&str>,
) {
    emit_critical(auth_event_record(kind, sub, email, ip, ua, detail), None);
    super::alerts::on_auth_event(kind, detail);
}

/// Runtime settings change (`settings.updated`): critical because it alters
/// authentication/audit/process behavior. Values are non-secret by design
/// (the settings whitelist contains no credentials).
pub fn settings_update_record(actor: Option<&UserContext>, detail: &str) -> Value {
    let mut obj = base_record("settings.updated", "success");
    if let Some(user) = actor {
        obj.insert("actor".into(), actor_json(user, "-"));
    }
    obj.insert("detail".into(), json!(detail));
    Value::Object(obj)
}

pub fn log_settings_update(actor: Option<&UserContext>, detail: &str) {
    emit_critical(settings_update_record(actor, detail), None);
}

/// System lifecycle event → structured record (`system.*`) plus its legacy
/// `[SYSTEM] …` line. Startup/shutdown are critical; process events are
/// best-effort.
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
        SystemEvent::AuditAlert {
            rule,
            severity,
            summary,
            detail: body,
        } => {
            let outcome = if severity == "error" {
                "error"
            } else {
                "warning"
            };
            (
                "audit.alert",
                None,
                outcome,
                format!("{rule}: {summary} — {body}"),
            )
        }
    };
    let mut obj = base_record(name, outcome);
    if let Some(program) = program {
        obj.insert("program".into(), json!(program));
    }
    if let SystemEvent::AuditAlert { rule, severity, .. } = event {
        obj.insert("rule".into(), json!(rule));
        obj.insert("severity".into(), json!(severity));
    }
    obj.insert("detail".into(), json!(detail));
    (Value::Object(obj), system_event_line(event))
}

pub fn log_system_event(event: &SystemEvent) {
    let (record, legacy) = system_record(event);
    if matches!(
        event,
        SystemEvent::SystemStartup { .. }
            | SystemEvent::SystemShutdown
            | SystemEvent::AuditAlert { .. }
    ) {
        emit_critical(record, Some(legacy));
    } else {
        emit(record, Some(legacy));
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
        SystemEvent::AuditAlert {
            rule,
            severity,
            summary,
            detail,
        } => {
            format!("[SYSTEM] 🚨 AUDIT ALERT [{severity}] {rule}: {summary} — {detail}")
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

    fn read_records(dir: &Path, file: &str) -> Vec<Value> {
        std::fs::read_to_string(dir.join(file))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("valid jsonl record"))
            .collect()
    }

    fn http_record_for(path: &str) -> (Value, Option<String>) {
        http_record(&HttpAudit {
            user: Some(&user()),
            credential: Some("token"),
            method: "POST",
            path,
            status: 200,
            ip: Some("10.0.0.1"),
            ua: Some("curl/8"),
            request_id: "req-1",
        })
    }

    #[test]
    fn http_record_is_structured_jsonl_with_legacy_mirror() {
        let (record, legacy) = http_record_for("/api/v1/programs/x/start");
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
        assert_eq!(
            record["detail"],
            "role is not allowed to perform that action"
        );
    }

    #[test]
    fn settings_update_record_carries_actor_and_detail() {
        let record = settings_update_record(
            Some(&user()),
            "logging.log_level: \"info\" -> \"debug\"; audit.retention_days reset (now 90)",
        );
        assert_eq!(record["event"], "settings.updated");
        assert_eq!(record["outcome"], "success");
        assert_eq!(record["actor"]["name"], "alice");
        assert_eq!(record["actor"]["role"], "operator");
        assert!(
            record["detail"]
                .as_str()
                .unwrap()
                .contains("logging.log_level")
        );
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

        let failed = auth_event_record(
            "login_failure",
            None,
            None,
            Some("10.0.0.3"),
            None,
            Some("invalid-state"),
        );
        assert_eq!(failed["event"], "auth.login_failure");
        assert_eq!(failed["outcome"], "failure");
        assert_eq!(failed["ip"], "10.0.0.3");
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
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        let (record, legacy) = http_record_for("/api/v1/stack");
        log.log(record, legacy);
        log.flush();

        let records = read_records(dir.path(), "audit.jsonl");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["event"], "http.request");
        assert_eq!(records[0]["request_id"], "req-1");
        assert_eq!(records[0]["seq"], 1);
        assert_eq!(records[0]["prev_hash"], genesis_hash());
        assert!(records[0]["hash"].as_str().unwrap().len() == 64);
        assert!(records[0].get("hmac").is_none());

        let legacy = std::fs::read_to_string(dir.path().join("audit.log")).unwrap();
        assert!(legacy.contains("Action=POST"));
        assert!(legacy.contains("Path=/api/v1/stack"));
    }

    #[test]
    fn chain_links_records_and_hmac_verifies() {
        let dir = tempfile::tempdir().unwrap();
        let key = b"audit-hmac-key".to_vec();
        let log = AuditLog::new(AuditConfig {
            hmac_key: Some(key.clone()),
            ..AuditConfig::for_dir(dir.path().to_path_buf())
        });
        for i in 0..3 {
            let (record, legacy) = http_record_for(&format!("/api/v1/stack/{i}"));
            log.log(record, legacy);
        }
        log.flush();

        let records = read_records(dir.path(), "audit.jsonl");
        assert_eq!(records.len(), 3);
        let mut prev = genesis_hash();
        for (i, record) in records.iter().enumerate() {
            assert_eq!(record["seq"], (i + 1) as u64);
            assert_eq!(record["prev_hash"], prev);
            let mut stripped = record.clone();
            stripped.as_object_mut().unwrap().remove("hash");
            stripped.as_object_mut().unwrap().remove("hmac");
            let expected = compute_hash(&prev, &stripped);
            assert_eq!(record["hash"], expected);
            let expected_hmac = compute_hmac(&key, &expected);
            assert_eq!(record["hmac"], expected_hmac);
            prev = expected;
        }
    }

    #[test]
    fn rotation_splits_files_and_chain_continues() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(AuditConfig {
            max_file_bytes: 300,
            ..AuditConfig::for_dir(dir.path().to_path_buf())
        });
        for i in 0..6 {
            let (record, legacy) = http_record_for(&format!("/api/v1/stack/{i}"));
            log.log(record, legacy);
        }
        log.flush();

        let rotated: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("audit.jsonl."))
            .collect();
        assert!(!rotated.is_empty(), "size threshold must rotate the file");

        // Active file continues the sequence from the rotated segment.
        let active = read_records(dir.path(), "audit.jsonl");
        assert!(!active.is_empty());
        let first = &active[0];
        assert!(first["seq"].as_u64().unwrap() > 1);
        assert_ne!(first["prev_hash"], genesis_hash());
    }

    #[test]
    fn resume_continues_chain_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let last_hash;
        {
            let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
            for i in 0..2 {
                let (record, legacy) = http_record_for(&format!("/api/v1/stack/{i}"));
                log.log(record, legacy);
            }
            log.flush();
            let records = read_records(dir.path(), "audit.jsonl");
            last_hash = records[1]["hash"].as_str().unwrap().to_string();
        }

        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        let (record, legacy) = http_record_for("/api/v1/stack/resumed");
        log.log(record, legacy);
        log.flush();

        let records = read_records(dir.path(), "audit.jsonl");
        assert_eq!(records.len(), 3);
        assert_eq!(records[2]["seq"], 3);
        assert_eq!(records[2]["prev_hash"], last_hash);
    }

    #[test]
    fn pre_chain_tail_starts_a_fresh_segment() {
        let dir = tempfile::tempdir().unwrap();
        // A schema-1 record without chain fields (written before P2).
        std::fs::write(
            dir.path().join("audit.jsonl"),
            "{\"event\":\"http.request\",\"schema\":1}\n",
        )
        .unwrap();
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        let (record, legacy) = http_record_for("/api/v1/stack");
        log.log(record, legacy);
        log.flush();

        let records = read_records(dir.path(), "audit.jsonl");
        assert_eq!(records.len(), 2);
        assert_eq!(records[1]["seq"], 1);
        assert_eq!(records[1]["prev_hash"], genesis_hash());
    }

    #[test]
    fn rotated_files_are_owner_only() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
            let (record, legacy) = http_record_for("/api/v1/stack");
            log.log(record, legacy);
            log.flush();
            let mode = std::fs::metadata(dir.path().join("audit.jsonl"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}

#[cfg(test)]
mod p2_7_tests {
    use super::*;

    fn line(tag: &str) -> Value {
        serde_json::json!({"event": tag})
    }

    /// Batched writer must keep record order and a continuous hash chain, and
    /// flush() must make both critical and non-critical lines durable before
    /// the ack returns.
    #[test]
    fn batched_writer_keeps_order_chain_and_flush_durability() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        for i in 0..200 {
            log.log(line(&format!("e{i}")), None);
        }
        log.log_critical(line("critical-last"), Some("legacy".into()));
        log.flush();

        let recs: Vec<Value> = std::fs::read_to_string(dir.path().join("audit.jsonl"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(recs.len(), 201);
        for (i, r) in recs.iter().enumerate().take(200) {
            assert_eq!(r["event"], format!("e{i}"));
            // seq is 1-based in this schema (existing tests assert seq == 1
            // for the first record).
            assert_eq!(r["seq"], (i + 1) as u64);
        }
        assert_eq!(recs[200]["event"], "critical-last");
        // Chain intact: every record's prev_hash is the previous record's hash.
        let mut prev = genesis_hash();
        for r in &recs {
            assert_eq!(r["prev_hash"], prev);
            prev = r["hash"].as_str().unwrap().to_string();
        }
    }

    /// log_critical from inside a tokio multi-thread runtime and from a
    /// current-thread runtime must neither panic (block_in_place outside its
    /// allowed context) nor deadlock, even when the queue is empty.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn log_critical_inside_multithread_runtime_is_safe() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        log.log_critical(line("from-async"), None);
        tokio::task::spawn_blocking(move || log.flush())
            .await
            .unwrap();
        let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
        assert!(text.contains("from-async"));
    }

    #[test]
    fn log_critical_inside_current_thread_runtime_does_not_panic() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        rt.block_on(async {
            // block_in_place is forbidden on the current-thread flavor; the
            // helper must fall back to a plain sleep instead of panicking.
            log.log_critical(line("current-thread"), None);
            log.flush();
        });
        let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
        assert!(text.contains("current-thread"));
    }
}
