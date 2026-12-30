use super::*;

#[test]
fn secrets_equal_is_length_sensitive() {
    assert!(secrets_equal("abc", "abc"));
    assert!(!secrets_equal("abc", "abd"));
    assert!(!secrets_equal("abc", "ab"));
}

#[test]
fn masks_secrets_in_env() {
    assert_eq!(mask_secret_value("DB_PASSWORD", "x"), "********");
    assert_eq!(mask_secret_value("PORT", "8080"), "8080");
}

#[test]
fn plugin_id_rules() {
    assert!(is_valid_plugin_id("security"));
    assert!(is_valid_plugin_id("ui"));
    assert!(!is_valid_plugin_id("../ui"));
    assert!(!is_valid_plugin_id("Security"));
}

#[test]
fn ota_blocks_metadata_and_http() {
    assert!(
        validate_outbound_url("http://cdn.example/app.tar.gz", FetchUrlPolicy::OtaArtifact)
            .is_err()
    );
    assert!(
        validate_outbound_url(
            "https://169.254.169.254/latest/meta-data",
            FetchUrlPolicy::OtaArtifact
        )
        .is_err()
    );
    assert!(
        validate_outbound_url(
            "https://releases.example.com/app.tar.gz",
            FetchUrlPolicy::OtaArtifact
        )
        .is_ok()
    );
    // Private ranges stay blocked through the mapped spelling…
    assert!(
        validate_outbound_url(
            "https://[::ffff:10.0.0.5]/app.tar.gz",
            FetchUrlPolicy::OtaArtifact
        )
        .is_err()
    );
    // …while loopback dev targets stay allowed in either spelling.
    assert!(
        validate_outbound_url(
            "https://[::ffff:127.0.0.1]/app.tar.gz",
            FetchUrlPolicy::OtaArtifact
        )
        .is_ok()
    );
}

#[test]
fn webhook_blocks_loopback_and_metadata_allows_public() {
    use FetchUrlPolicy::Webhook;
    // Daemon's own API and localhost must not be webhook targets.
    assert!(validate_outbound_url("http://127.0.0.1:9002/api/v1/programs", Webhook).is_err());
    assert!(validate_outbound_url("http://localhost:9002/hook", Webhook).is_err());
    assert!(validate_outbound_url("http://[::1]:9002/hook", Webhook).is_err());
    // Cloud metadata.
    assert!(validate_outbound_url("http://169.254.169.254/latest/meta-data", Webhook).is_err());
    assert!(
        validate_outbound_url(
            "http://metadata.google.internal/computeMetadata/v1",
            Webhook
        )
        .is_err()
    );
    // Plain http to a public host stays allowed (self-hosted IM gateways);
    // private LAN ranges are operator-configured and not resolved here.
    assert!(validate_outbound_url("https://hooks.example.com/services/x", Webhook).is_ok());
    assert!(validate_outbound_url("http://hooks.example.com/hook", Webhook).is_ok());
}

/// Regression: the hand-rolled host extraction compared raw spellings, so
/// WHATWG-legal IPv4 encodings slipped past the loopback/metadata checks
/// while the HTTP client still connected to 127.0.0.1 / 169.254.169.254.
/// Hosts are now canonicalized with the url crate before any check.
#[test]
fn webhook_rejects_obfuscated_and_metadata_targets() {
    use FetchUrlPolicy::Webhook;
    // Decimal/hex/octal IPv4 encodings of 127.0.0.1 and 169.254.169.254.
    for host in ["2130706433", "0x7f000001", "0177.0.0.1", "2852039166"] {
        let url = format!("http://{host}/hook");
        assert!(
            validate_outbound_url(&url, Webhook).is_err(),
            "obfuscated host must be rejected: {url}"
        );
    }
    // Trailing-dot hostname tricks.
    assert!(validate_outbound_url("http://localhost./hook", Webhook).is_err());
    assert!(validate_outbound_url("http://metadata.google.internal./x", Webhook).is_err());
    // Metadata endpoints outside the canonical two.
    assert!(validate_outbound_url("http://100.100.100.200/latest/meta-data/", Webhook).is_err());
    assert!(validate_outbound_url("http://169.254.170.2/v2/credentials", Webhook).is_err());
    assert!(validate_outbound_url("http://[fd00:ec2::254]/computeMetadata/v1", Webhook).is_err());
    // 0.0.0.0 reaches the local host on Linux.
    assert!(validate_outbound_url("http://0.0.0.0:9002/hook", Webhook).is_err());
    // IPv6-mapped loopback.
    assert!(validate_outbound_url("http://[::ffff:127.0.0.1]/hook", Webhook).is_err());
    // Public IPv6 literals stay reachable (previously rejected as "missing host").
    assert!(validate_outbound_url("https://[2001:db8::1]/hook", Webhook).is_ok());
}

#[test]
fn health_allows_loopback() {
    assert!(
        validate_outbound_url("http://127.0.0.1:8080/health", FetchUrlPolicy::HealthCheck).is_ok()
    );
}

#[test]
fn event_hook_blocks_metadata_allows_loopback_and_public() {
    use FetchUrlPolicy::EventHook;
    // Local receivers are first-party integrations for root-configured hooks.
    assert!(validate_outbound_url("http://127.0.0.1:5000/hook", EventHook).is_ok());
    assert!(validate_outbound_url("http://localhost:9090/alerts", EventHook).is_ok());
    assert!(validate_outbound_url("http://[::1]:9090/alerts", EventHook).is_ok());
    // Cloud metadata / ECS task credentials stay blocked.
    assert!(validate_outbound_url("http://169.254.169.254/latest/meta-data", EventHook).is_err());
    assert!(validate_outbound_url("http://169.254.170.2/v2/credentials", EventHook).is_err());
    assert!(validate_outbound_url("http://100.100.100.200/latest/meta-data/", EventHook).is_err());
    assert!(
        validate_outbound_url(
            "https://metadata.google.internal/computeMetadata/v1",
            EventHook
        )
        .is_err()
    );
    assert!(validate_outbound_url("http://[fd00:ec2::254]/computeMetadata/v1", EventHook).is_err());
    // Public and private-LAN receivers stay operator-configurable.
    assert!(validate_outbound_url("https://hooks.example.com/services/x", EventHook).is_ok());
    assert!(validate_outbound_url("http://gateway.lan.internal/hook", EventHook).is_ok());
}

#[test]
fn oidc_endpoints_require_https_except_loopback_and_block_metadata() {
    use FetchUrlPolicy::OidcEndpoint;
    // A local development IdP may speak plain http on loopback.
    assert!(validate_outbound_url("http://127.0.0.1:8080/token", OidcEndpoint).is_ok());
    assert!(validate_outbound_url("http://localhost:8080/jwks", OidcEndpoint).is_ok());
    // Remote endpoints must be https.
    assert!(validate_outbound_url("http://idp.example.com/token", OidcEndpoint).is_err());
    assert!(validate_outbound_url("https://idp.example.com/token", OidcEndpoint).is_ok());
    // A hijacked config must not turn the daemon into a metadata client.
    assert!(
        validate_outbound_url("http://169.254.169.254/latest/meta-data", OidcEndpoint).is_err()
    );
    assert!(
        validate_outbound_url(
            "https://metadata.google.internal/computeMetadata/v1",
            OidcEndpoint
        )
        .is_err()
    );
    // Self-hosted IdPs on a private LAN stay allowed (admin-configured URL).
    assert!(validate_outbound_url("https://10.0.0.5/realms/super", OidcEndpoint).is_ok());
}

#[test]
fn ui_path_rejects_traversal() {
    assert!(sanitize_ui_asset_path("/../etc/passwd").is_none());
    assert_eq!(
        sanitize_ui_asset_path("assets/app.js").as_deref(),
        Some("assets/app.js")
    );
}

#[test]
fn loopback_bind_hosts() {
    assert!(is_loopback_bind_host("127.0.0.1"));
    assert!(is_loopback_bind_host("localhost"));
    assert!(is_loopback_bind_host("::1"));
    assert!(!is_loopback_bind_host("0.0.0.0"));
    assert!(!is_loopback_bind_host("192.168.1.1"));
}

#[test]
fn socket_mode_parsing() {
    assert_eq!(parse_socket_mode("").unwrap(), 0o600);
    assert_eq!(parse_socket_mode("0600").unwrap(), 0o600);
    assert_eq!(parse_socket_mode("0o660").unwrap(), 0o660);
    assert_eq!(parse_socket_mode("640").unwrap(), 0o640);
    assert!(
        parse_socket_mode("0666").is_err(),
        "world-writable must be refused"
    );
    assert!(parse_socket_mode("0662").is_err());
    assert!(parse_socket_mode("888").is_err());
    assert!(parse_socket_mode("abc").is_err());
    assert!(parse_socket_mode("06000").is_err());
    assert!(
        parse_socket_mode("0").is_err(),
        "empty-ish 0 is not an octal mode string"
    );
}

#[test]
fn confined_log_path_stays_under_log_dir() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    std::fs::create_dir_all(&log_dir).unwrap();

    let nested = log_dir.join("apps").join("out.log");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    std::fs::write(&nested, "").unwrap();

    let resolved = resolve_confined_log_path(&log_dir, "apps/out.log").expect("relative path");
    assert!(resolved.starts_with(std::fs::canonicalize(&log_dir).unwrap()));

    assert!(resolve_confined_log_path(&log_dir, "../outside.log").is_err());
    assert!(resolve_confined_log_path(&log_dir, "/etc/passwd").is_err());
}

#[test]
fn confined_log_path_rejects_outside_paths_without_creating_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");
    std::fs::create_dir_all(&log_dir).unwrap();

    // An absolute path outside log_dir must be rejected WITHOUT the daemon
    // creating its parent directories (the old order created
    // /opt/elsewhere before rejecting the path).
    let outside_parent = dir.path().join("elsewhere/deep");
    assert!(resolve_confined_log_path(&log_dir, "/opt/elsewhere/deep/app.log").is_err());
    assert!(
        !outside_parent.exists(),
        "side effect: parent directory was created for a rejected path"
    );

    // In-log_dir subdirectories are still created on demand.
    let created = resolve_confined_log_path(&log_dir, "apps/sub/out.log").expect("inside path");
    assert!(created.starts_with(std::fs::canonicalize(&log_dir).unwrap()));
    assert!(log_dir.join("apps/sub").is_dir());
}
