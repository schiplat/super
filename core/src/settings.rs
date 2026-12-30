//! Runtime-tunable core settings managed from the Web UI.
//!
//! Only a fixed whitelist of non-secret, runtime-safe `super.toml` fields can
//! be overridden from `GET/PUT /api/v1/settings`. Effective precedence is:
//! persisted override (`<data>/settings.json`) > `conf/super.toml` > built-in
//! default. Every field has a default and is validated on write.
//!
//! Listener / auth-secret / storage-path / license settings stay file-managed
//! and are exposed read-only (secrets masked) with a restart note.
//!
//! Notify plugin settings are intentionally out of scope: the notify plugin
//! owns `conf/notify.toml` and its own API/UI.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use anyhow::{Context, bail};
use common::UserContext;
use common::config::{LogDriver, LogTimestamp, ServerConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::ManagerHandle;

/// Version of the persisted overrides file.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// How a setting takes effect after it is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    /// Applied to the running daemon on the next request/operation.
    Immediate,
    /// Applied on the next scheduled maintenance pass (e.g. daily prune).
    NextOperation,
    /// Applied to processes started after the change.
    NextProcess,
}

#[derive(Debug, Clone, Copy)]
enum ValueKind {
    Int { min: u64, max: u64 },
    Text { allowed: &'static [&'static str] },
    EnvFilter,
}

struct SettingDef {
    key: &'static str,
    section: &'static str,
    field: &'static str,
    label: &'static str,
    description: &'static str,
    apply: ApplyMode,
    kind: ValueKind,
}

const SETTING_DEFS: &[SettingDef] = &[
    SettingDef {
        key: "logging.log_level",
        section: "logging",
        field: "log_level",
        label: "Log level",
        description: "Daemon tracing filter (for example info, debug, or super_core=debug).",
        apply: ApplyMode::Immediate,
        kind: ValueKind::EnvFilter,
    },
    SettingDef {
        key: "audit.retention_days",
        section: "audit",
        field: "retention_days",
        label: "Audit retention (days)",
        description: "Days to keep rotated audit files; 0 keeps them forever.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 0,
            max: 36_500,
        },
    },
    SettingDef {
        key: "audit.max_file_mb",
        section: "audit",
        field: "max_file_mb",
        label: "Audit file size (MB)",
        description: "Rotate audit.jsonl / audit.log once they reach this size.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 1,
            max: 10_240,
        },
    },
    SettingDef {
        key: "audit.alert_failed_logins",
        section: "audit",
        field: "alert_failed_logins",
        label: "Failed-login alert threshold",
        description: "Failed authentications per IP within the window before an alert; 0 disables.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 0,
            max: 100_000,
        },
    },
    SettingDef {
        key: "audit.alert_failed_logins_window_secs",
        section: "audit",
        field: "alert_failed_logins_window_secs",
        label: "Failed-login alert window (s)",
        description: "Window in seconds for the failed-login alert threshold.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 1,
            max: 86_400,
        },
    },
    SettingDef {
        key: "audit.alert_denied",
        section: "audit",
        field: "alert_denied",
        label: "Denied-request alert threshold",
        description: "Denied requests (403/429) per IP within the window before an alert; 0 disables.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 0,
            max: 100_000,
        },
    },
    SettingDef {
        key: "audit.alert_denied_window_secs",
        section: "audit",
        field: "alert_denied_window_secs",
        label: "Denied-request alert window (s)",
        description: "Window in seconds for the denied-request alert threshold.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 1,
            max: 86_400,
        },
    },
    SettingDef {
        key: "server.auth_max_failures",
        section: "server",
        field: "auth_max_failures",
        label: "Auth failure lockout threshold",
        description: "Failed authentications per peer IP before a lockout; 0 disables throttling.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 0,
            max: 100_000,
        },
    },
    SettingDef {
        key: "server.auth_failure_window",
        section: "server",
        field: "auth_failure_window",
        label: "Auth failure window (s)",
        description: "Failure/lockout window in seconds for the auth throttle.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 1,
            max: 86_400,
        },
    },
    SettingDef {
        key: "server.flapping_window",
        section: "server",
        field: "flapping_window",
        label: "Flapping window (s)",
        description: "Window in seconds for flapping detection.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int {
            min: 1,
            max: 86_400,
        },
    },
    SettingDef {
        key: "server.flapping_threshold",
        section: "server",
        field: "flapping_threshold",
        label: "Flapping restart threshold",
        description: "Restarts allowed within the flapping window before a program is held.",
        apply: ApplyMode::Immediate,
        kind: ValueKind::Int { min: 1, max: 1_000 },
    },
    SettingDef {
        key: "storage.events_keep_days",
        section: "storage",
        field: "events_keep_days",
        label: "Event history retention (days)",
        description: "Days to keep persisted event history; 0 keeps everything.",
        apply: ApplyMode::NextOperation,
        kind: ValueKind::Int {
            min: 0,
            max: 36_500,
        },
    },
    SettingDef {
        key: "child_logging.driver",
        section: "child_logging",
        field: "driver",
        label: "Child log driver",
        description: "Where child process logs are written.",
        apply: ApplyMode::NextProcess,
        kind: ValueKind::Text {
            allowed: &["file", "stdout"],
        },
    },
    SettingDef {
        key: "child_logging.max_size_mb",
        section: "child_logging",
        field: "max_size_mb",
        label: "Child log size (MB)",
        description: "Rotate a child process log once it reaches this size.",
        apply: ApplyMode::NextProcess,
        kind: ValueKind::Int {
            min: 1,
            max: 10_240,
        },
    },
    SettingDef {
        key: "child_logging.max_backups",
        section: "child_logging",
        field: "max_backups",
        label: "Child log backups",
        description: "Number of rotated child log files to keep.",
        apply: ApplyMode::NextProcess,
        kind: ValueKind::Int { min: 0, max: 1_000 },
    },
    SettingDef {
        key: "child_logging.max_line_size_kb",
        section: "child_logging",
        field: "max_line_size_kb",
        label: "Child log max line (KB)",
        description: "Maximum captured length of a single child log line.",
        apply: ApplyMode::NextProcess,
        kind: ValueKind::Int { min: 1, max: 1_024 },
    },
    SettingDef {
        key: "child_logging.timestamp",
        section: "child_logging",
        field: "timestamp",
        label: "Child log timestamp",
        description: "Prefix captured child log lines with a local/UTC timestamp or none.",
        apply: ApplyMode::NextProcess,
        kind: ValueKind::Text {
            allowed: &["local", "utc", "none"],
        },
    },
];

fn find_def(key: &str) -> Option<&'static SettingDef> {
    SETTING_DEFS.iter().find(|d| d.key == key)
}

fn def_min(def: &SettingDef) -> Option<i64> {
    match def.kind {
        ValueKind::Int { min, .. } => Some(min as i64),
        _ => None,
    }
}

fn def_max(def: &SettingDef) -> Option<i64> {
    match def.kind {
        ValueKind::Int { max, .. } => Some(max as i64),
        _ => None,
    }
}

fn def_allowed(def: &SettingDef) -> Vec<String> {
    match def.kind {
        ValueKind::Text { allowed } => allowed.iter().map(|s| (*s).to_string()).collect(),
        _ => Vec::new(),
    }
}

/// Read one whitelisted setting from a resolved config.
pub fn get_value(config: &ServerConfig, key: &str) -> Value {
    match key {
        "logging.log_level" => json!(config.logging.log_level),
        "audit.retention_days" => json!(config.audit.retention_days),
        "audit.max_file_mb" => json!(config.audit.max_file_mb),
        "audit.alert_failed_logins" => json!(config.audit.alert_failed_logins),
        "audit.alert_failed_logins_window_secs" => {
            json!(config.audit.alert_failed_logins_window_secs)
        }
        "audit.alert_denied" => json!(config.audit.alert_denied),
        "audit.alert_denied_window_secs" => json!(config.audit.alert_denied_window_secs),
        "server.auth_max_failures" => json!(config.server.auth_max_failures),
        "server.auth_failure_window" => json!(config.server.auth_failure_window),
        "server.flapping_window" => json!(config.server.flapping_window),
        "server.flapping_threshold" => json!(config.server.flapping_threshold),
        "storage.events_keep_days" => json!(config.storage.events_keep_days),
        "child_logging.driver" => json!(match config.child_logging.driver {
            LogDriver::File => "file",
            LogDriver::Stdout => "stdout",
        }),
        "child_logging.max_size_mb" => json!(config.child_logging.max_size_mb),
        "child_logging.max_backups" => json!(config.child_logging.max_backups),
        "child_logging.max_line_size_kb" => json!(config.child_logging.max_line_size_kb),
        "child_logging.timestamp" => json!(match config.child_logging.timestamp {
            LogTimestamp::Local => "local",
            LogTimestamp::Utc => "utc",
            LogTimestamp::None => "none",
        }),
        _ => Value::Null,
    }
}

fn normalize_value(def: &SettingDef, raw: &Value) -> anyhow::Result<Value> {
    match def.kind {
        ValueKind::Int { min, max } => {
            let n = raw.as_u64().ok_or_else(|| {
                anyhow::anyhow!(
                    "invalid setting '{}': expected a non-negative integer",
                    def.key
                )
            })?;
            if n < min || n > max {
                bail!(
                    "invalid setting '{}': must be between {min} and {max} (got {n})",
                    def.key
                );
            }
            Ok(json!(n))
        }
        ValueKind::Text { allowed } => {
            let s = raw
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid setting '{}': expected a string", def.key))?
                .trim();
            if s.is_empty() {
                bail!("invalid setting '{}': must not be empty", def.key);
            }
            if !allowed.is_empty() && !allowed.contains(&s) {
                bail!(
                    "invalid setting '{}': must be one of {}",
                    def.key,
                    allowed.join(", ")
                );
            }
            Ok(json!(s))
        }
        ValueKind::EnvFilter => {
            let s = raw
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid setting '{}': expected a string", def.key))?
                .trim();
            if s.is_empty() {
                bail!("invalid setting '{}': must not be empty", def.key);
            }
            tracing_subscriber::EnvFilter::try_new(s).map_err(|e| {
                anyhow::anyhow!("invalid setting '{}': invalid log filter: {e}", def.key)
            })?;
            Ok(json!(s))
        }
    }
}

fn set_value(config: &mut ServerConfig, key: &str, value: &Value) -> anyhow::Result<()> {
    let def = find_def(key).ok_or_else(|| anyhow::anyhow!("unknown setting '{key}'"))?;
    let normalized = normalize_value(def, value)?;
    let uint = || normalized.as_u64().unwrap_or_default();
    let text = || normalized.as_str().unwrap_or_default().to_string();
    match key {
        "logging.log_level" => config.logging.log_level = text(),
        "audit.retention_days" => config.audit.retention_days = uint(),
        "audit.max_file_mb" => config.audit.max_file_mb = uint(),
        "audit.alert_failed_logins" => config.audit.alert_failed_logins = uint() as u32,
        "audit.alert_failed_logins_window_secs" => {
            config.audit.alert_failed_logins_window_secs = uint()
        }
        "audit.alert_denied" => config.audit.alert_denied = uint() as u32,
        "audit.alert_denied_window_secs" => config.audit.alert_denied_window_secs = uint(),
        "server.auth_max_failures" => config.server.auth_max_failures = uint() as u32,
        "server.auth_failure_window" => config.server.auth_failure_window = uint(),
        "server.flapping_window" => config.server.flapping_window = uint(),
        "server.flapping_threshold" => config.server.flapping_threshold = uint() as usize,
        "storage.events_keep_days" => config.storage.events_keep_days = uint(),
        "child_logging.driver" => {
            config.child_logging.driver = match text().as_str() {
                "stdout" => LogDriver::Stdout,
                _ => LogDriver::File,
            };
        }
        "child_logging.max_size_mb" => config.child_logging.max_size_mb = uint(),
        "child_logging.max_backups" => config.child_logging.max_backups = uint() as u32,
        "child_logging.max_line_size_kb" => config.child_logging.max_line_size_kb = uint(),
        "child_logging.timestamp" => {
            config.child_logging.timestamp = match text().as_str() {
                "utc" => LogTimestamp::Utc,
                "none" => LogTimestamp::None,
                _ => LogTimestamp::Local,
            };
        }
        _ => bail!("unknown setting '{key}'"),
    }
    Ok(())
}

// ------------------------------------------------------------------ API types

#[derive(Debug, Clone, Serialize)]
pub struct SettingItem {
    pub key: String,
    pub section: String,
    pub field: String,
    pub value: Value,
    pub default: Value,
    /// `override` (Web-managed), `file` (`super.toml`), or `default`.
    pub source: String,
    pub apply: ApplyMode,
    pub label: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowed_values: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadOnlyItem {
    pub key: String,
    pub value: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsResponse {
    pub version: u32,
    pub config_file: String,
    pub store_file: String,
    pub settings: Vec<SettingItem>,
    pub read_only: Vec<ReadOnlyItem>,
}

/// Body of `PUT /api/v1/settings`: map of key -> new value; `null` removes the
/// persisted override (reverting to `super.toml`/default).
#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
pub struct SettingChange {
    pub key: String,
    pub old: Value,
    pub new: Value,
    pub reset: bool,
}

#[derive(Debug)]
pub struct PreparedUpdate {
    pub config: ServerConfig,
    pub overrides: BTreeMap<String, Value>,
    pub changes: Vec<SettingChange>,
    /// Normalized changes to replay at commit time (`Value::Null` = reset).
    /// commit() re-applies these onto the CURRENT overrides under the write
    /// lock so a concurrent PUT between prepare and commit cannot have its
    /// keys silently dropped by a wholesale candidate replacement.
    pub normalized_changes: BTreeMap<String, Value>,
}

// --------------------------------------------------------------- persistence

#[derive(Debug, Serialize, Deserialize)]
struct PersistedSettings {
    #[serde(default = "default_schema_version")]
    version: u32,
    #[serde(default)]
    settings: BTreeMap<String, Value>,
}

fn default_schema_version() -> u32 {
    SETTINGS_SCHEMA_VERSION
}

/// Persisted runtime-setting overrides plus the in-memory base config.
pub struct SettingsStore {
    store_path: PathBuf,
    config_path: PathBuf,
    base: RwLock<ServerConfig>,
    overrides: RwLock<BTreeMap<String, Value>>,
    write_lock: Mutex<()>,
}

impl SettingsStore {
    /// Open (creating nothing until the first write) the overrides store.
    ///
    /// A malformed JSON file fails startup so the operator notices; an
    /// individually invalid entry is ignored with a warning (falling back to
    /// `super.toml`/default) instead of bricking the daemon.
    pub fn open(
        store_path: PathBuf,
        config_path: PathBuf,
        base: ServerConfig,
    ) -> anyhow::Result<Self> {
        let mut overrides = BTreeMap::new();
        if store_path.exists() {
            let content = std::fs::read_to_string(&store_path)
                .with_context(|| format!("read settings store {}", store_path.display()))?;
            if !content.trim().is_empty() {
                let persisted: PersistedSettings = serde_json::from_str(&content)
                    .with_context(|| format!("parse settings store {}", store_path.display()))?;
                for (key, raw) in persisted.settings {
                    let Some(def) = find_def(&key) else {
                        continue;
                    };
                    match normalize_value(def, &raw) {
                        Ok(v) => {
                            overrides.insert(key, v);
                        }
                        Err(e) => eprintln!("[settings] ignoring invalid persisted value: {e}"),
                    }
                }
            }
        }
        Ok(Self {
            store_path,
            config_path,
            base: RwLock::new(base),
            overrides: RwLock::new(overrides),
            write_lock: Mutex::new(()),
        })
    }

    /// Update the base config (e.g. after the effective auth secret is
    /// resolved during bootstrap). Overrides are re-applied on top.
    pub fn set_base_config(&self, config: ServerConfig) {
        *self.base.write().unwrap_or_else(|e| e.into_inner()) = config;
    }

    pub fn store_path(&self) -> &std::path::Path {
        &self.store_path
    }

    fn effective_with(&self, overrides: &BTreeMap<String, Value>) -> ServerConfig {
        let mut config = self.base.read().unwrap_or_else(|e| e.into_inner()).clone();
        for (key, value) in overrides {
            if let Err(e) = set_value(&mut config, key, value) {
                tracing::warn!(setting = %key, error = %e, "ignoring invalid runtime setting override");
            }
        }
        config
    }

    /// Base config (`super.toml` + bootstrap resolution) with overrides applied.
    pub fn effective_config(&self) -> ServerConfig {
        let overrides = self
            .overrides
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.effective_with(&overrides)
    }

    fn load_file_keys(&self) -> BTreeSet<String> {
        let Ok(content) = std::fs::read_to_string(&self.config_path) else {
            return BTreeSet::new();
        };
        let Ok(value) = toml::from_str::<toml::Value>(&content) else {
            return BTreeSet::new();
        };
        let mut keys = BTreeSet::new();
        for def in SETTING_DEFS {
            if value
                .get(def.section)
                .and_then(|section| section.get(def.field))
                .is_some()
            {
                keys.insert(def.key.to_string());
            }
        }
        keys
    }

    /// Describe every editable setting (effective value, default, source) and
    /// the file-managed settings shown read-only.
    pub fn describe(&self) -> SettingsResponse {
        let effective = self.effective_config();
        let defaults = ServerConfig::default();
        let file_keys = self.load_file_keys();
        let overrides = self.overrides.read().unwrap_or_else(|e| e.into_inner());
        let settings = SETTING_DEFS
            .iter()
            .map(|def| {
                let source = if overrides.contains_key(def.key) {
                    "override"
                } else if file_keys.contains(def.key) {
                    "file"
                } else {
                    "default"
                };
                SettingItem {
                    key: def.key.to_string(),
                    section: def.section.to_string(),
                    field: def.field.to_string(),
                    value: get_value(&effective, def.key),
                    default: get_value(&defaults, def.key),
                    source: source.to_string(),
                    apply: def.apply,
                    label: def.label.to_string(),
                    description: def.description.to_string(),
                    min: def_min(def),
                    max: def_max(def),
                    allowed_values: def_allowed(def),
                }
            })
            .collect();
        SettingsResponse {
            version: SETTINGS_SCHEMA_VERSION,
            config_file: self.config_path.display().to_string(),
            store_file: self.store_path.display().to_string(),
            settings,
            read_only: build_read_only(&effective),
        }
    }

    /// Validate a batch of changes and compute the resulting overrides/config.
    /// A `null` value removes the persisted override (reverts to file/default).
    pub fn prepare_update(
        &self,
        changes: &BTreeMap<String, Value>,
    ) -> anyhow::Result<PreparedUpdate> {
        let current = self
            .overrides
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut candidate = current.clone();
        let mut normalized_changes = BTreeMap::new();
        for (key, raw) in changes {
            let Some(def) = find_def(key) else {
                bail!("unknown setting '{key}'");
            };
            if raw.is_null() {
                candidate.remove(key);
                normalized_changes.insert(key.clone(), Value::Null);
            } else {
                let normalized = normalize_value(def, raw)?;
                candidate.insert(key.clone(), normalized.clone());
                normalized_changes.insert(key.clone(), normalized);
            }
        }
        let old_config = self.effective_with(&current);
        let config = self.effective_with(&candidate);
        let mut touched: BTreeSet<&String> = current.keys().chain(candidate.keys()).collect();
        let mut change_keys: Vec<&String> = changes.keys().collect();
        change_keys.sort();
        for key in change_keys {
            touched.insert(key);
        }
        let mut changes_out = Vec::new();
        for key in touched {
            let was = current.get(key);
            let now = candidate.get(key);
            if was == now {
                continue;
            }
            changes_out.push(SettingChange {
                key: key.clone(),
                old: get_value(&old_config, key),
                new: get_value(&config, key),
                reset: was.is_some() && now.is_none(),
            });
        }
        Ok(PreparedUpdate {
            config,
            overrides: candidate,
            changes: changes_out,
            normalized_changes,
        })
    }

    /// Persist the changes replayed onto the CURRENT overrides (owner-only)
    /// and swap them in.
    pub fn commit(&self, prepared: &PreparedUpdate) -> anyhow::Result<()> {
        // Serialize the whole read-merge-write cycle: the candidate computed at
        // prepare time is a stale snapshot, so two concurrent PUTs touching
        // different keys must both survive — merging under the write lock (and
        // only there) keeps the later commit from clobbering the earlier one.
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let candidate: BTreeMap<String, Value> = {
            let current = self.overrides.read().unwrap_or_else(|e| e.into_inner());
            let mut merged = current.clone();
            for (key, val) in &prepared.normalized_changes {
                if val.is_null() {
                    merged.remove(key);
                } else {
                    merged.insert(key.clone(), val.clone());
                }
            }
            merged
        };
        if let Some(parent) = self.store_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create settings dir {}", parent.display()))?;
        }
        let persisted = PersistedSettings {
            version: SETTINGS_SCHEMA_VERSION,
            settings: candidate.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&persisted)?;
        let tmp = self
            .store_path
            .with_extension(format!("json.tmp.{}", std::process::id()));
        if let Err(e) = common::sensitive_file::write_owner_only(&tmp, &bytes) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e).with_context(|| format!("write settings store {}", tmp.display()));
        }
        if let Err(e) = std::fs::rename(&tmp, &self.store_path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e)
                .with_context(|| format!("replace settings store {}", self.store_path.display()));
        }
        let _ = common::sensitive_file::ensure_owner_only(&self.store_path);
        *self.overrides.write().unwrap_or_else(|e| e.into_inner()) = candidate;
        Ok(())
    }
}

fn build_read_only(config: &ServerConfig) -> Vec<ReadOnlyItem> {
    const RESTART: &str = "Restart required";
    const HIDDEN_RESTART: &str = "Hidden · restart required";
    const RELOAD: &str = "Reload required";
    let item = |key: &str, value: String, note: &str| ReadOnlyItem {
        key: key.to_string(),
        value,
        note: note.to_string(),
    };
    let auth_secret = if config
        .server
        .auth_secret
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        "configured (hidden)"
    } else {
        "not set"
    };
    let hmac = if config.audit.hmac_key_file.is_some()
        || config
            .audit
            .hmac_key
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        "configured (hidden)"
    } else {
        "not set"
    };
    let license = if config
        .license
        .as_ref()
        .and_then(|l| l.key.as_deref())
        .is_some_and(|s| !s.trim().is_empty())
    {
        "configured (hidden)"
    } else {
        "not set"
    };
    let audit_dir = match &config.audit.dir {
        Some(dir) => dir.display().to_string(),
        None => format!("{} (default)", config.storage.log_dir.display()),
    };
    let socket = config
        .server
        .socket
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "disabled".to_string());
    let pidfile = config
        .server
        .pidfile
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "default".to_string());
    let includes = if config.include.files.is_empty() {
        "none".to_string()
    } else {
        config.include.files.join(", ")
    };
    vec![
        item("server.host", config.server.host.clone(), RESTART),
        item("server.port", config.server.port.to_string(), RESTART),
        item("server.socket", socket, RESTART),
        item(
            "server.socket_only",
            config.server.socket_only.to_string(),
            RESTART,
        ),
        item(
            "server.socket_mode",
            config.server.socket_mode.clone(),
            RESTART,
        ),
        item("server.daemon", config.server.daemon.to_string(), RESTART),
        item("server.pidfile", pidfile, RESTART),
        item(
            "server.shutdown_timeout",
            config.server.shutdown_timeout.to_string(),
            RESTART,
        ),
        item(
            "server.request_timeout_secs",
            config.server.request_timeout_secs.to_string(),
            RESTART,
        ),
        item(
            "server.enable_docs",
            config.server.enable_docs.to_string(),
            RESTART,
        ),
        item(
            "server.auth_secret",
            auth_secret.to_string(),
            HIDDEN_RESTART,
        ),
        item(
            "storage.data_file",
            config.storage.data_file.display().to_string(),
            RESTART,
        ),
        item(
            "storage.log_dir",
            config.storage.log_dir.display().to_string(),
            RESTART,
        ),
        item(
            "storage.events_file",
            config.storage.events_file.display().to_string(),
            RESTART,
        ),
        item("audit.dir", audit_dir, RESTART),
        item("audit.hmac_key", hmac.to_string(), HIDDEN_RESTART),
        item("license.key", license.to_string(), HIDDEN_RESTART),
        item("include.files", includes, RELOAD),
        item(
            "event_hooks",
            format!("{} hook(s)", config.event_hooks.len()),
            RELOAD,
        ),
    ]
}

// ------------------------------------------------------------------- runtime

static GLOBAL: OnceLock<SettingsStore> = OnceLock::new();
type LogReloader = Arc<dyn Fn(String) -> anyhow::Result<()> + Send + Sync>;
static LOG_RELOADER: OnceLock<LogReloader> = OnceLock::new();

/// Install the process-wide settings store (bootstrap).
pub fn install(store: SettingsStore) {
    let _ = GLOBAL.set(store);
}

/// The installed settings store, if bootstrap ran.
pub fn global() -> Option<&'static SettingsStore> {
    GLOBAL.get()
}

/// Current settings snapshot for `GET /api/v1/settings`.
pub fn current() -> Option<SettingsResponse> {
    GLOBAL.get().map(SettingsStore::describe)
}

/// Register the tracing log-level reload callback (bootstrap).
pub fn install_log_reloader(reloader: LogReloader) {
    let _ = LOG_RELOADER.set(reloader);
}

fn reload_log_level(level: &str) -> anyhow::Result<()> {
    match LOG_RELOADER.get() {
        Some(reloader) => reloader(level.to_string()),
        None => Ok(()),
    }
}

/// Apply persisted overrides onto a freshly parsed `super.toml` config so
/// `super reload` keeps Web-managed values (precedence: override > file).
pub fn apply_overrides(config: &mut ServerConfig) {
    let Some(store) = GLOBAL.get() else {
        return;
    };
    let overrides = store.overrides.read().unwrap_or_else(|e| e.into_inner());
    for (key, value) in overrides.iter() {
        if let Err(e) = set_value(config, key, value) {
            tracing::warn!(setting = %key, error = %e, "ignoring invalid runtime setting override");
        }
    }
}

/// Push the non-log components of an effective config into the process-wide
/// runtime guards (alerts, audit writer limits, auth throttle).
pub fn apply_sync_components(config: &ServerConfig) {
    crate::auth::alerts::configure(&config.audit);
    crate::auth::audit::update_limits(
        config.audit.retention_days,
        config.audit.max_file_mb.max(1).saturating_mul(1024 * 1024),
    );
    crate::auth::AuthThrottle::configure_shared(
        config.server.auth_max_failures,
        Duration::from_secs(config.server.auth_failure_window.max(1)),
    );
}

/// Persist, apply, and audit a batch of setting changes.
pub async fn update(
    changes: BTreeMap<String, Value>,
    manager: Option<&ManagerHandle>,
    actor: Option<&UserContext>,
) -> anyhow::Result<SettingsResponse> {
    let store = GLOBAL
        .get()
        .ok_or_else(|| anyhow::anyhow!("settings store is not available"))?;
    let prepared = store.prepare_update(&changes)?;
    if prepared.changes.is_empty() {
        return Ok(store.describe());
    }

    let old_log_level = store.effective_config().logging.log_level;
    let new_log_level = prepared.config.logging.log_level.clone();
    let log_changed = new_log_level != old_log_level;
    if log_changed {
        reload_log_level(&new_log_level)
            .with_context(|| format!("apply log level '{new_log_level}'"))?;
    }
    if let Err(e) = store.commit(&prepared) {
        if log_changed {
            let _ = reload_log_level(&old_log_level);
        }
        return Err(e);
    }
    apply_sync_components(&prepared.config);
    if let Some(handle) = manager
        && let Err(e) = handle.apply_config(prepared.config.clone()).await
    {
        tracing::warn!(error = %e, "failed to push runtime settings to manager");
    }

    let detail = prepared
        .changes
        .iter()
        .map(|c| {
            if c.reset {
                format!("{} reset (now {})", c.key, c.new)
            } else {
                format!("{}: {} -> {}", c.key, c.old, c.new)
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    crate::auth::audit::log_settings_update(actor, &detail);

    Ok(store.describe())
}

#[cfg(test)]
#[path = "tests/settings_tests.rs"]
mod tests;
