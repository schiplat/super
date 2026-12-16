use super::*;

#[test]
fn legacy_top_level_auth_secret_detection() {
    assert!(legacy_top_level_auth_secret_present(
        "auth_secret = \"x\"\n[server]\nhost = \"127.0.0.1\"\n"
    ));
    assert!(!legacy_top_level_auth_secret_present(
        "[server]\nauth_secret = \"x\"\nhost = \"127.0.0.1\"\n"
    ));
    assert!(!legacy_top_level_auth_secret_present(
        "# auth_secret = \"x\"\n[server]\nhost = \"127.0.0.1\"\n"
    ));
}

#[test]
fn auth_secret_under_server_parses() {
    let cfg: ServerConfig = toml::from_str(
        r#"
            [server]
            auth_secret = "s3cret"
            host = "127.0.0.1"
            "#,
    )
    .unwrap();
    assert_eq!(cfg.server.auth_secret.as_deref(), Some("s3cret"));
}

#[test]
fn stale_ota_section_in_super_toml_is_ignored() {
    // No compatibility: leftover `[ota]` is not part of ServerConfig and
    // must not affect parsing (serde ignores unknown tables by default).
    let cfg: ServerConfig = toml::from_str(
        r#"
            [server]
            host = "127.0.0.1"
            port = 9002

            [ota]
            download_timeout = 1
            verify_timeout = 1
            "#,
    )
    .unwrap();
    assert_eq!(cfg.server.host, "127.0.0.1");
    assert_eq!(cfg.server.port, 9002);
}

#[test]
fn audit_section_defaults_and_overrides() {
    let cfg: ServerConfig = toml::from_str("[server]\nhost = \"127.0.0.1\"\n").unwrap();
    assert_eq!(cfg.audit.retention_days, 180);
    assert_eq!(cfg.audit.max_file_mb, 50);
    assert!(cfg.audit.dir.is_none());
    assert!(cfg.audit.hmac_key.is_none());
    assert!(cfg.audit.hmac_key_file.is_none());
    assert_eq!(cfg.audit.alert_failed_logins, 10);
    assert_eq!(cfg.audit.alert_failed_logins_window_secs, 300);
    assert_eq!(cfg.audit.alert_denied, 20);
    assert_eq!(cfg.audit.alert_denied_window_secs, 300);

    let cfg: ServerConfig = toml::from_str(
        r#"
            [audit]
            retention_days = 365
            max_file_mb = 100
            dir = "var/audit"
            hmac_key = "k"
            "#,
    )
    .unwrap();
    assert_eq!(cfg.audit.retention_days, 365);
    assert_eq!(cfg.audit.max_file_mb, 100);
    assert_eq!(
        cfg.audit.dir.as_deref(),
        Some(std::path::Path::new("var/audit"))
    );
    assert_eq!(cfg.audit.hmac_key.as_deref(), Some("k"));
}
