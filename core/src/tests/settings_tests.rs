use super::*;
use common::config::{AuditSection, LicenseSection, ServerConfig};

fn store_with(dir: &std::path::Path, base: ServerConfig) -> SettingsStore {
    SettingsStore::open(dir.join("settings.json"), dir.join("super.toml"), base).unwrap()
}

#[test]
fn every_setting_has_a_default_and_starts_from_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with(dir.path(), ServerConfig::default());
    let response = store.describe();
    assert_eq!(response.settings.len(), SETTING_DEFS.len());
    for item in &response.settings {
        assert!(!item.default.is_null(), "{} has no default", item.key);
        assert_eq!(
            item.value, item.default,
            "{} effective != default",
            item.key
        );
        assert_eq!(item.source, "default", "{}", item.key);
        assert!(!item.label.is_empty());
        assert!(!item.description.is_empty());
    }
}

#[test]
fn precedence_override_beats_file_beats_default() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("super.toml"),
        "[logging]\nlog_level = \"warn\"\n[audit]\nretention_days = 90\n",
    )
    .unwrap();
    let base: ServerConfig =
        toml::from_str(&std::fs::read_to_string(dir.path().join("super.toml")).unwrap()).unwrap();
    let store = store_with(dir.path(), base);

    let before = store.describe();
    let log = before
        .settings
        .iter()
        .find(|s| s.key == "logging.log_level")
        .unwrap();
    assert_eq!(log.value, json!("warn"));
    assert_eq!(log.source, "file");
    let retention = before
        .settings
        .iter()
        .find(|s| s.key == "audit.retention_days")
        .unwrap();
    assert_eq!(retention.value, json!(90));
    assert_eq!(retention.source, "file");
    let max_mb = before
        .settings
        .iter()
        .find(|s| s.key == "audit.max_file_mb")
        .unwrap();
    assert_eq!(max_mb.source, "default");
    assert_eq!(max_mb.value, json!(50));

    let mut changes = BTreeMap::new();
    changes.insert("logging.log_level".to_string(), json!("debug"));
    changes.insert("audit.retention_days".to_string(), json!(30));
    let prepared = store.prepare_update(&changes).unwrap();
    assert_eq!(prepared.config.logging.log_level, "debug");
    assert_eq!(prepared.config.audit.retention_days, 30);
    store.commit(&prepared).unwrap();

    let after = store.describe();
    let log = after
        .settings
        .iter()
        .find(|s| s.key == "logging.log_level")
        .unwrap();
    assert_eq!(log.value, json!("debug"));
    assert_eq!(log.source, "override");

    // Reset the retention override: falls back to the file value (90).
    let mut reset = BTreeMap::new();
    reset.insert("audit.retention_days".to_string(), Value::Null);
    let prepared = store.prepare_update(&reset).unwrap();
    assert!(prepared.changes[0].reset);
    assert_eq!(prepared.changes[0].new, json!(90));
    store.commit(&prepared).unwrap();
    let after_reset = store.describe();
    let retention = after_reset
        .settings
        .iter()
        .find(|s| s.key == "audit.retention_days")
        .unwrap();
    assert_eq!(retention.value, json!(90));
    assert_eq!(retention.source, "file");

    // Persisted overrides survive reopening the store.
    let reopened = store_with(
        dir.path(),
        toml::from_str(&std::fs::read_to_string(dir.path().join("super.toml")).unwrap()).unwrap(),
    );
    let persisted = reopened.describe();
    let log = persisted
        .settings
        .iter()
        .find(|s| s.key == "logging.log_level")
        .unwrap();
    assert_eq!(log.value, json!("debug"));
    assert_eq!(log.source, "override");
}

#[test]
fn invalid_and_unknown_values_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with(dir.path(), ServerConfig::default());
    for (key, value, needle) in [
        ("notify.channels", json!([]), "unknown setting"),
        ("logging.log_level", json!("((("), "invalid log filter"),
        ("logging.log_level", json!(""), "must not be empty"),
        ("server.auth_failure_window", json!(0), "between 1"),
        ("audit.max_file_mb", json!(0), "between 1"),
        (
            "storage.events_keep_days",
            json!("30"),
            "non-negative integer",
        ),
        ("child_logging.driver", json!("syslog"), "must be one of"),
        ("child_logging.timestamp", json!("epoch"), "must be one of"),
    ] {
        let mut changes = BTreeMap::new();
        changes.insert(key.to_string(), value);
        let err = store.prepare_update(&changes).unwrap_err().to_string();
        assert!(err.contains(needle), "{key}: {err}");
    }
}

#[test]
fn update_maps_every_editable_field_onto_the_config() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with(dir.path(), ServerConfig::default());
    let mut changes = BTreeMap::new();
    for (key, value) in [
        ("logging.log_level", json!("trace")),
        ("audit.retention_days", json!(45)),
        ("audit.max_file_mb", json!(10)),
        ("audit.alert_failed_logins", json!(4)),
        ("audit.alert_failed_logins_window_secs", json!(60)),
        ("audit.alert_denied", json!(8)),
        ("audit.alert_denied_window_secs", json!(120)),
        ("server.auth_max_failures", json!(5)),
        ("server.auth_failure_window", json!(30)),
        ("server.flapping_window", json!(15)),
        ("server.flapping_threshold", json!(3)),
        ("storage.events_keep_days", json!(7)),
        ("child_logging.driver", json!("stdout")),
        ("child_logging.max_size_mb", json!(20)),
        ("child_logging.max_backups", json!(2)),
        ("child_logging.max_line_size_kb", json!(32)),
        ("child_logging.timestamp", json!("utc")),
    ] {
        changes.insert(key.to_string(), value);
    }
    let prepared = store.prepare_update(&changes).unwrap();
    assert_eq!(prepared.changes.len(), SETTING_DEFS.len());
    let c = &prepared.config;
    assert_eq!(c.logging.log_level, "trace");
    assert_eq!(c.audit.retention_days, 45);
    assert_eq!(c.audit.max_file_mb, 10);
    assert_eq!(c.audit.alert_failed_logins, 4);
    assert_eq!(c.audit.alert_failed_logins_window_secs, 60);
    assert_eq!(c.audit.alert_denied, 8);
    assert_eq!(c.audit.alert_denied_window_secs, 120);
    assert_eq!(c.server.auth_max_failures, 5);
    assert_eq!(c.server.auth_failure_window, 30);
    assert_eq!(c.server.flapping_window, 15);
    assert_eq!(c.server.flapping_threshold, 3);
    assert_eq!(c.storage.events_keep_days, 7);
    assert_eq!(c.child_logging.driver, LogDriver::Stdout);
    assert_eq!(c.child_logging.max_size_mb, 20);
    assert_eq!(c.child_logging.max_backups, 2);
    assert_eq!(c.child_logging.max_line_size_kb, 32);
    assert_eq!(c.child_logging.timestamp, LogTimestamp::Utc);
}

#[test]
fn secrets_are_masked_and_no_notify_fields_are_exposed() {
    let dir = tempfile::tempdir().unwrap();
    let mut base = ServerConfig::default();
    base.server.auth_secret = Some("super-secret-value".into());
    base.audit.hmac_key = Some("hmac-secret-value".into());
    base.license = Some(LicenseSection {
        key: Some("license-secret-value".into()),
        strict: false,
    });
    let store = store_with(dir.path(), base);
    let response = store.describe();
    let text = serde_json::to_string(&response).unwrap();
    assert!(!text.contains("super-secret-value"));
    assert!(!text.contains("hmac-secret-value"));
    assert!(!text.contains("license-secret-value"));
    assert!(!text.to_lowercase().contains("notify"));
    let auth = response
        .read_only
        .iter()
        .find(|r| r.key == "server.auth_secret")
        .unwrap();
    assert_eq!(auth.value, "configured (hidden)");
    for item in &response.settings {
        assert!(!item.key.starts_with("notify"));
    }
}

#[test]
fn store_file_is_written_owner_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_with(dir.path(), ServerConfig::default());
    let mut changes = BTreeMap::new();
    changes.insert("audit.retention_days".to_string(), json!(12));
    let prepared = store.prepare_update(&changes).unwrap();
    store.commit(&prepared).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store.store_path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
    let raw = std::fs::read_to_string(store.store_path()).unwrap();
    assert!(raw.contains("audit.retention_days"));
}

#[test]
fn audit_section_defaults_are_exposed_for_ui() {
    // Guard the audit defaults the settings UI advertises.
    let d = AuditSection::default();
    assert_eq!(d.retention_days, 180);
    assert_eq!(d.max_file_mb, 50);
    assert_eq!(d.alert_failed_logins, 10);
    assert_eq!(d.alert_failed_logins_window_secs, 300);
    assert_eq!(d.alert_denied, 20);
    assert_eq!(d.alert_denied_window_secs, 300);
}

#[tokio::test]
async fn module_update_persists_applies_and_resets() {
    let dir = tempfile::tempdir().unwrap();
    install(store_with(dir.path(), ServerConfig::default()));

    let mut changes = BTreeMap::new();
    changes.insert("server.auth_max_failures".to_string(), json!(7));
    changes.insert("logging.log_level".to_string(), json!("debug"));
    let response = update(changes, None, None).await.unwrap();
    let failures = response
        .settings
        .iter()
        .find(|s| s.key == "server.auth_max_failures")
        .unwrap();
    assert_eq!(failures.value, json!(7));
    assert_eq!(failures.source, "override");
    let log = response
        .settings
        .iter()
        .find(|s| s.key == "logging.log_level")
        .unwrap();
    assert_eq!(log.value, json!("debug"));

    // `super reload` re-applies persisted overrides on top of super.toml.
    let mut reloaded = ServerConfig::default();
    apply_overrides(&mut reloaded);
    assert_eq!(reloaded.server.auth_max_failures, 7);
    assert_eq!(reloaded.logging.log_level, "debug");

    // The throttle guard sees the live value immediately.
    assert!(crate::auth::AuthThrottle::shared().enabled());

    // Reset reverts to the default and persists the removal.
    let mut reset = BTreeMap::new();
    reset.insert("server.auth_max_failures".to_string(), Value::Null);
    let response = update(reset, None, None).await.unwrap();
    let failures = response
        .settings
        .iter()
        .find(|s| s.key == "server.auth_max_failures")
        .unwrap();
    assert_eq!(failures.value, json!(20));
    assert_eq!(failures.source, "default");
}
