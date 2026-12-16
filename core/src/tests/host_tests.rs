use super::*;
use tempfile::TempDir;

#[test]
fn scan_finds_so_files() {
    let tmp = TempDir::new().unwrap();
    let plugins = tmp.path().join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::write(plugins.join("notify.so"), b"fake").unwrap();
    std::fs::write(plugins.join("readme.txt"), b"x").unwrap();

    let ids = scan_plugin_stems(&plugins);
    assert_eq!(ids, vec!["notify"]);
}

#[test]
fn scan_finds_dylib_files() {
    let tmp = TempDir::new().unwrap();
    let plugins = tmp.path().join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::write(plugins.join("isolation.dylib"), b"fake").unwrap();

    let ids = scan_plugin_stems(&plugins);
    assert_eq!(ids, vec!["isolation"]);
}

#[test]
fn missing_license_is_oss() {
    let tmp = TempDir::new().unwrap();
    let host = PluginHost::discover(tmp.path(), "1.1.9");
    assert_eq!(host.mode, RunMode::Oss);
    assert!(host.licensed_plugins.is_empty());
}

#[test]
fn invalid_license_with_plugins_refuses_when_enforced() {
    let tmp = TempDir::new().unwrap();
    let conf = tmp.path().join("conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(
        conf.join("super.toml"),
        "[license]\nkey = \"not-a-license\"\n",
    )
    .unwrap();
    let plugins = tmp.path().join("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    std::fs::write(plugins.join("notify.so"), b"fake").unwrap();

    let host = PluginHost::discover(tmp.path(), "1.1.9");
    let reason = host.license_degraded_reason.as_deref().unwrap();
    let config = common::config::ServerConfig::default();
    assert!(
        enforce_license_degradation_policy(
            reason,
            &config,
            &host.installed_plugins,
            &conf.join("super.toml"),
        )
        .is_err()
    );
}

#[test]
fn invalid_license_loopback_dev_allows_degrade() {
    let tmp = TempDir::new().unwrap();
    let conf = tmp.path().join("conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(
        conf.join("super.toml"),
        "[license]\nkey = \"not-a-license\"\n",
    )
    .unwrap();

    let host = PluginHost::discover(tmp.path(), "1.1.9");
    let reason = host.license_degraded_reason.as_deref().unwrap();
    let config = common::config::ServerConfig::default();
    enforce_license_degradation_policy(
        reason,
        &config,
        &host.installed_plugins,
        &conf.join("super.toml"),
    )
    .unwrap();
}

#[test]
fn retired_plugin_grants_are_noops() {
    // Old licenses may carry `security` / `ui` grants; both are built into
    // superd now and must not require a file on disk or trigger warnings.
    assert!(RETIRED_PLUGIN_IDS.contains(&"security"));
    assert!(RETIRED_PLUGIN_IDS.contains(&"ui"));
    assert!(!RETIRED_PLUGIN_IDS.contains(&"notify"));
    assert!(!RETIRED_PLUGIN_IDS.contains(&"isolation"));
}
