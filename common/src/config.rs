use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn default_star() -> Vec<String> {
    vec!["*".to_string()]
}

fn default_hook_timeout() -> u64 {
    30
}

/// OSS: global event hook (Supervisor `[eventlistener]` equivalent).
/// Either runs a local command with JSON on stdin, or POSTs the event JSON to
/// a webhook `url`, when a system event fires.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EventHookConfig {
    /// Shell command to run. Ignored when `url` is set.
    #[serde(default)]
    pub command: String,
    /// HTTP(S) webhook URL. When set, the event JSON is POSTed here instead of
    /// running `command` (native webhook mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Extra headers for webhook mode (e.g. `Authorization`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<HashMap<String, String>>,
    #[serde(default = "default_star")]
    pub events: Vec<String>,
    #[serde(default = "default_star")]
    pub programs: Vec<String>,
    #[serde(default = "default_true")]
    pub r#async: bool,
    #[serde(default = "default_hook_timeout")]
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

fn default_true() -> bool {
    true
}

/// Signed subscription key in `conf/super.toml` (`[license] key = "..."`).
#[derive(Debug, Deserialize, Clone, Default)]
pub struct LicenseSection {
    pub key: Option<String>,
    /// When true, invalid or incompatible license keys refuse startup (no OSS fallback).
    #[serde(default)]
    pub strict: bool,
}

#[derive(Debug, Deserialize, Clone, Default)]
pub struct ServerConfig {
    #[serde(default)]
    pub license: Option<LicenseSection>,

    #[serde(default)]
    pub server: ServerSection,
    #[serde(default)]
    pub storage: StorageSection,
    #[serde(default)]
    pub logging: LoggingSection,
    /// Operation audit stream settings (`logs/audit.jsonl`).
    #[serde(default)]
    pub audit: AuditSection,
    // Child process log settings
    #[serde(default)]
    pub child_logging: ChildLoggingSection,

    #[serde(default)]
    pub include: IncludeSection,

    /// Global event hooks: run shell commands on system events (JSON on stdin).
    #[serde(default)]
    pub event_hooks: Vec<EventHookConfig>,
}

/// Detect a legacy `[webhook]` table in raw `super.toml` content (removed from schema).
pub fn legacy_webhook_section_present(content: &str) -> bool {
    content.lines().any(|line| {
        let header = line.split('#').next().unwrap_or("").trim();
        header == "[webhook]"
    })
}

/// User-facing message when `[webhook]` is still present in `super.toml`.
pub const LEGACY_WEBHOOK_SECTION_MSG: &str = "[webhook] in super.toml is not supported — use [[event_hooks]] for local scripts or conf/notify.toml with the notify plugin for HTTP/IM alerts";

/// Detect a legacy top-level `auth_secret` key (must be under `[server]` only).
pub fn legacy_top_level_auth_secret_present(content: &str) -> bool {
    let Ok(value) = toml::from_str::<toml::Value>(content) else {
        return false;
    };
    value
        .as_table()
        .is_some_and(|t| t.contains_key("auth_secret"))
}

/// User-facing message when top-level `auth_secret` is still present.
pub const LEGACY_TOP_LEVEL_AUTH_SECRET_MSG: &str = "auth_secret must be under [server] in conf/super.toml (not a top-level key). Example:\n\
     [server]\n\
     auth_secret = \"…\"";

#[derive(Debug, Deserialize, Clone, Default)]
pub struct IncludeSection {
    // Glob patterns, e.g. ["/etc/super/conf.d/*.json"]
    pub files: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ServerSection {
    /// Admin Bearer secret. Non-empty enables the static-secret auth gate (or
    /// acts as the break-glass credential when SSO is enabled). Required for
    /// non-loopback TCP binds unless SSO or another gate is active. Must live
    /// under `[server]` (not top-level).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_secret: Option<String>,

    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_shutdown_timeout")]
    pub shutdown_timeout: u64,

    // Flapping detection
    // Window length in seconds (default 60)
    #[serde(default = "default_flapping_window")]
    pub flapping_window: u64,

    // Max restarts allowed within the window (default 5)
    #[serde(default = "default_flapping_threshold")]
    pub flapping_threshold: usize,

    // Enable API docs
    #[serde(default = "default_enable_docs")] // dev: true, production: false
    pub enable_docs: bool,

    /// Self-daemonize after startup (Unix only). Default false — use foreground under
    /// systemd/Docker. Conflicts with systemd service environments.
    #[serde(default)]
    pub daemon: bool,

    /// Optional pidfile path. Relative paths resolve under `SUPER_ROOT`.
    /// When daemonizing and unset, defaults to `run/superd.pid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pidfile: Option<PathBuf>,

    /// Optional Unix socket endpoint for the API. Relative paths resolve under
    /// `SUPER_ROOT` (e.g. `run/superd.sock`). Default: none (TCP only).
    ///
    /// The socket file is created with `socket_mode` permissions (default 0600,
    /// owner-only) and is removed on clean shutdown. On startup superd refuses to
    /// replace a symlink, a non-socket file, or a socket held by another live
    /// listener, and unlinks only stale sockets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<PathBuf>,

    /// Unix socket file permission mode (octal string, e.g. `"0600"`).
    /// Only the owner can connect by default. World-writable modes are refused.
    #[serde(default = "default_socket_mode")]
    pub socket_mode: String,

    /// Bind only the Unix socket and skip the TCP listener entirely.
    #[serde(default)]
    pub socket_only: bool,

    /// Whole-request wall-clock budget for the API (seconds). 0 disables the
    /// limit. Applies to every route (core + plugin + UI fallback); plugin
    /// FFI calls carry their own tighter 10s budget. Default 30.
    #[serde(default = "default_request_timeout")]
    pub request_timeout_secs: u64,

    /// Failed-auth (401) count per peer IP inside `auth_failure_window` that
    /// triggers a lockout for the rest of that window. Applies to every auth
    /// gate; keyed by socket peer address (a reverse proxy shares one IP — see
    /// `core/src/auth/throttle.rs`). 0 disables. Default 20.
    #[serde(default = "default_auth_max_failures")]
    pub auth_max_failures: u32,

    /// Failure/lockout window for `auth_max_failures` in seconds. Default 60.
    #[serde(default = "default_auth_failure_window")]
    pub auth_failure_window: u64,
}

/// Default failed-auth threshold before a per-IP lockout.
pub const DEFAULT_AUTH_MAX_FAILURES: u32 = 20;
/// Default failure/lockout window in seconds.
pub const DEFAULT_AUTH_FAILURE_WINDOW: u64 = 60;

fn default_auth_max_failures() -> u32 {
    DEFAULT_AUTH_MAX_FAILURES
}

fn default_auth_failure_window() -> u64 {
    DEFAULT_AUTH_FAILURE_WINDOW
}

/// Default Unix socket permission mode as an octal string.
fn default_socket_mode() -> String {
    format!("{:04o}", crate::security::DEFAULT_SOCKET_MODE)
}

// Manual Default impl using helper functions above
impl Default for ServerSection {
    fn default() -> Self {
        Self {
            auth_secret: None,
            host: default_host(),
            port: default_port(),
            shutdown_timeout: default_shutdown_timeout(),
            flapping_window: default_flapping_window(),
            flapping_threshold: default_flapping_threshold(),
            enable_docs: default_enable_docs(),
            daemon: false,
            pidfile: None,
            socket: None,
            socket_mode: default_socket_mode(),
            socket_only: false,
            request_timeout_secs: default_request_timeout(),
            auth_max_failures: default_auth_max_failures(),
            auth_failure_window: default_auth_failure_window(),
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct StorageSection {
    #[serde(default = "default_data_file")]
    pub data_file: PathBuf,
    #[serde(default = "default_log_dir")]
    pub log_dir: PathBuf,
    /// Location of the SQLite event-history database. Relative paths resolve
    /// under `SUPER_ROOT`. Defaults to `./data/events.db`.
    #[serde(default = "default_events_file")]
    pub events_file: PathBuf,
    /// Retention window (days) for persisted event history. Events older than
    /// this are pruned once per day. `0` keeps everything.
    #[serde(default = "default_events_keep_days")]
    pub events_keep_days: u64,
}

impl StorageSection {
    /// Resolve relative `[storage]` paths under `SUPER_ROOT`.
    pub fn resolve_under_root(&self, root: &std::path::Path) -> Self {
        use crate::resolve_storage_path;
        Self {
            data_file: resolve_storage_path(root, &self.data_file),
            log_dir: resolve_storage_path(root, &self.log_dir),
            events_file: resolve_storage_path(root, &self.events_file),
            events_keep_days: self.events_keep_days,
        }
    }
}

impl Default for StorageSection {
    fn default() -> Self {
        Self {
            data_file: default_data_file(),
            log_dir: default_log_dir(),
            events_file: default_events_file(),
            events_keep_days: default_events_keep_days(),
        }
    }
}

// Log driver enum
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum LogDriver {
    #[default]
    File,
    Stdout,
}

// Default File for backward compatibility

#[derive(Debug, Deserialize, Clone)]
pub struct LoggingSection {
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_log_max_mb")]
    pub log_max_mb: u64,
    #[serde(default = "default_log_backups")]
    pub log_backups: u32,
}

impl Default for LoggingSection {
    fn default() -> Self {
        Self {
            log_level: default_log_level(),
            log_max_mb: default_log_max_mb(),
            log_backups: default_log_backups(),
        }
    }
}

fn default_audit_retention_days() -> u64 {
    180
}

fn default_audit_max_file_mb() -> u64 {
    50
}

fn default_alert_failed_logins() -> u32 {
    10
}

fn default_alert_denied() -> u32 {
    20
}

fn default_alert_window_secs() -> u64 {
    300
}

/// `[audit]` — operation audit stream (`logs/audit.jsonl`).
///
/// Every record is chained (`seq` / `prev_hash` / `hash`) so edits or
/// deletions are detectable; setting an HMAC key upgrades the chain from
/// unkeyed SHA-256 (tamper-evident) to keyed HMAC-SHA256 (tamper-resistant
/// for anyone without the key).
#[derive(Debug, Deserialize, Clone)]
pub struct AuditSection {
    /// Days to keep rotated audit files. `0` keeps them forever.
    #[serde(default = "default_audit_retention_days")]
    pub retention_days: u64,
    /// Rotate `audit.jsonl` / `audit.log` once they reach this size (MB).
    #[serde(default = "default_audit_max_file_mb")]
    pub max_file_mb: u64,
    /// Audit directory override. Absolute, or relative to the instance root.
    /// Defaults to `[storage].log_dir` (`<root>/logs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Optional HMAC-SHA256 key for keyed chain authentication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmac_key: Option<String>,
    /// Optional file holding the HMAC key (takes precedence over `hmac_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmac_key_file: Option<PathBuf>,
    /// Failed-auth alert threshold per IP within the window (`0` disables).
    #[serde(default = "default_alert_failed_logins")]
    pub alert_failed_logins: u32,
    /// Window for the failed-auth threshold, in seconds.
    #[serde(default = "default_alert_window_secs")]
    pub alert_failed_logins_window_secs: u64,
    /// Denied-request (403/429) alert threshold per IP within the window
    /// (`0` disables).
    #[serde(default = "default_alert_denied")]
    pub alert_denied: u32,
    /// Window for the denied-request threshold, in seconds.
    #[serde(default = "default_alert_window_secs")]
    pub alert_denied_window_secs: u64,
}

impl Default for AuditSection {
    fn default() -> Self {
        Self {
            retention_days: default_audit_retention_days(),
            max_file_mb: default_audit_max_file_mb(),
            dir: None,
            hmac_key: None,
            hmac_key_file: None,
            alert_failed_logins: default_alert_failed_logins(),
            alert_failed_logins_window_secs: default_alert_window_secs(),
            alert_denied: default_alert_denied(),
            alert_denied_window_secs: default_alert_window_secs(),
        }
    }
}

// Child log line timestamp mode: prefix each captured line with a timestamp.
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogTimestamp {
    #[default]
    Local,
    Utc,
    None,
}

#[derive(Debug, Deserialize, Clone)]
pub struct ChildLoggingSection {
    // Child log driver: file or stdout
    #[serde(default)]
    pub driver: LogDriver,

    #[serde(default = "default_child_max_mb")]
    pub max_size_mb: u64,
    #[serde(default = "default_child_backups")]
    pub max_backups: u32,

    // Max single-line log length (KB), default 16KB
    #[serde(default = "default_child_line_max_kb")]
    pub max_line_size_kb: u64,

    // Prefix child log lines with a timestamp: local | utc | none (default: local)
    #[serde(default)]
    pub timestamp: LogTimestamp,
}

impl Default for ChildLoggingSection {
    fn default() -> Self {
        Self {
            driver: LogDriver::default(),
            max_size_mb: default_child_max_mb(),
            max_backups: default_child_backups(),
            max_line_size_kb: default_child_line_max_kb(),
            timestamp: LogTimestamp::default(),
        }
    }
}

// Defaults helper functions
fn default_host() -> String {
    "127.0.0.1".to_string()
}
fn default_port() -> u16 {
    9002
}
fn default_shutdown_timeout() -> u64 {
    10
}
fn default_request_timeout() -> u64 {
    30
}
fn default_data_file() -> PathBuf {
    "./data/snapshot.json".into()
}
fn default_log_dir() -> PathBuf {
    "./logs".into()
}
fn default_events_file() -> PathBuf {
    "./data/events.db".into()
}
fn default_events_keep_days() -> u64 {
    30
}
fn default_log_level() -> String {
    "info".to_string()
}
fn default_log_max_mb() -> u64 {
    50
}
fn default_log_backups() -> u32 {
    5
}
fn default_child_max_mb() -> u64 {
    10
} // default 10MB
fn default_child_backups() -> u32 {
    5
} // default 5 backups
fn default_child_line_max_kb() -> u64 {
    16
} // default 16KB per line
fn default_flapping_window() -> u64 {
    60
}
fn default_flapping_threshold() -> usize {
    5
}
fn default_enable_docs() -> bool {
    false
} // OSS default off; enable for onboarding

/// Read `[server].auth_secret` from `conf/super.toml`.
pub fn read_auth_secret(config_path: &Path) -> anyhow::Result<Option<String>> {
    if !config_path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(config_path)?;
    if legacy_top_level_auth_secret_present(&content) {
        anyhow::bail!("{LEGACY_TOP_LEVEL_AUTH_SECRET_MSG}");
    }
    let config: ServerConfig = toml::from_str(&content)?;
    Ok(config
        .server
        .auth_secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

/// Read `[license].key` from `conf/super.toml`.
pub fn read_license_key(config_path: &Path) -> anyhow::Result<Option<String>> {
    if !config_path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(config_path)?;
    let value: toml::Value = toml::from_str(&content)?;
    Ok(value
        .get("license")
        .and_then(|v| v.get("key"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

/// Resolve license key: `SUPER_LICENSE` env overrides `[license].key` in super.toml.
pub fn resolve_license_key(config_path: &Path) -> anyhow::Result<Option<String>> {
    if let Ok(env_key) = std::env::var("SUPER_LICENSE") {
        let trimmed = env_key.trim();
        if !trimmed.is_empty() {
            return Ok(Some(trimmed.to_string()));
        }
    }
    read_license_key(config_path)
}

#[cfg(test)]
#[path = "tests/config_tests.rs"]
mod tests;
