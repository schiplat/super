pub mod api;
pub mod auth;
pub mod branding;
pub mod event_db;
pub mod logger;
pub mod manager;
pub mod process;
pub mod settings;
pub mod store;

pub mod artifact;
pub mod event_hooks;
pub mod extension;
pub mod health;
pub mod hooks;
pub mod plugin;

pub mod client;
pub mod monitor;
pub mod scheduler;

pub use crate::client::ManagerHandle;
pub mod config {
    pub use common::config::*;
}
use crate::config::ServerConfig;
use crate::extension::Extension;
use crate::manager::Manager;

use std::path::PathBuf;
use tokio::sync::{broadcast, mpsc};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, reload, util::SubscriberInitExt};

// Public core handle: holds everything needed for system lifecycle
pub struct SystemCore {
    pub config: ServerConfig,
    pub manager_handle: ManagerHandle,
    pub log_tx: broadcast::Sender<common::WsMessage>,
    pub shutdown_tx: broadcast::Sender<()>,
    pub shutdown_rx: broadcast::Receiver<()>,

    pub paths: SystemPaths,

    /// Where the effective `[server].auth_secret` came from (`config`,
    /// `generated`, `placeholder`); display-only.
    pub auth_secret_source: Option<&'static str>,

    // [Core Logic] Hold log guard so drop does not shut down the async log writer
    pub _log_guard: Option<WorkerGuard>,
}

#[derive(Clone, Debug)]
pub struct SystemPaths {
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub notify_file: PathBuf,
    pub state_file: PathBuf,
    pub log_dir: PathBuf,
    pub plugins_dir: PathBuf,
    /// SSO configuration, client secret and local sessions (owner-only).
    pub auth_db_file: PathBuf,
}

pub fn resolve_root() -> PathBuf {
    common::resolve_super_root()
}

// Bootstrap: env init, config load, logging, and Manager startup
pub async fn bootstrap(extension: Box<dyn Extension>) -> anyhow::Result<SystemCore> {
    // [Linux Only] Lower OOM score so the kernel is less likely to kill us under memory pressure
    #[cfg(target_os = "linux")]
    {
        let path = "/proc/self/oom_score_adj";
        if let Err(e) = tokio::fs::write(path, b"-1000").await {
            eprintln!("Failed to adjust OOM score: {}. Ignoring.", e);
        }
    }

    // 1. Resolve path layout
    let root = resolve_root();
    let conf_dir = root.join("conf");
    let run_dir = root.join("run");

    let paths = SystemPaths {
        root: root.clone(),
        config_file: conf_dir.join("super.toml"),
        notify_file: conf_dir.join("notify.toml"),
        state_file: root.join("data/snapshot.json"),
        log_dir: root.join("logs"),
        plugins_dir: root.join("plugins"),
        auth_db_file: root.join("data").join(common::AUTH_DB_FILE_NAME),
    };

    // Ensure plugin directory exists (drop-in `.so` files at startup).
    tokio::fs::create_dir_all(&paths.plugins_dir).await?;

    // 2. Load config (strict: parse errors fail fast)
    let server_config = if paths.config_file.exists() {
        let content = tokio::fs::read_to_string(&paths.config_file).await?;
        if common::config::legacy_webhook_section_present(&content) {
            return Err(anyhow::anyhow!(common::config::LEGACY_WEBHOOK_SECTION_MSG));
        }
        if common::config::legacy_top_level_auth_secret_present(&content) {
            return Err(anyhow::anyhow!(
                common::config::LEGACY_TOP_LEVEL_AUTH_SECRET_MSG
            ));
        }
        match toml::from_str::<ServerConfig>(&content) {
            Ok(c) => c,
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "Failed to parse config file {:?}: {}",
                    paths.config_file,
                    e
                ));
            }
        }
    } else {
        ServerConfig::default()
    };

    // Resolve `[storage]` paths under SUPER_ROOT (never relative to process CWD).
    let storage = server_config.storage.resolve_under_root(&root);
    if let Some(parent) = storage.data_file.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::create_dir_all(&storage.log_dir).await?;
    tokio::fs::create_dir_all(&conf_dir).await?;
    tokio::fs::create_dir_all(&run_dir).await?;

    // 2b. Load Web-managed runtime settings (override > super.toml > default)
    // before logging init so a persisted log-level override applies at startup.
    let mut settings_base = server_config.clone();
    settings_base.storage = storage.clone();
    let settings_store = crate::settings::SettingsStore::open(
        common::settings_file_path(&root, &storage.data_file),
        paths.config_file.clone(),
        settings_base,
    )?;
    let pre_effective = settings_store.effective_config();

    // 3. Init async logging (same resolved log_dir as child process logs)
    let file_appender = tracing_appender::rolling::daily(&storage.log_dir, "app.log");

    // Keep guard alive for ongoing log writes
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    // Support dynamic log level via reload layer
    let (filter, reload_handle) =
        reload::Layer::new(EnvFilter::new(&pre_effective.logging.log_level));

    let stdout_layer = tracing_subscriber::fmt::layer().with_target(true);
    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(non_blocking);

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stdout_layer)
        .with(file_layer)
        .try_init();

    tracing::info!("Super Core starting...");
    tracing::info!(
        root = ?root,
        config = ?paths.config_file,
        data = ?storage.data_file,
        logs = ?storage.log_dir,
    );

    // Resolve the effective auth secret (after logging init so the ephemeral
    // secret is visible in logs). A shipped `CHANGE-ME-…` placeholder never
    // authenticates on a non-loopback TCP bind — see common::auth_secret.
    let auth_secret_source: Option<&'static str>;
    let server_config = {
        let mut c = pre_effective;
        use common::auth_secret::EffectiveAuthSecret;
        let effective = common::auth_secret::effective_auth_secret(
            c.server.auth_secret.as_deref(),
            &root,
            &c.server.host,
            c.server.socket_only,
        )?;
        auth_secret_source = effective.source_label();
        c.server.auth_secret = match effective {
            EffectiveAuthSecret::None => None,
            EffectiveAuthSecret::Configured(secret) => Some(secret),
            EffectiveAuthSecret::PlaceholderLocal(secret) => {
                tracing::warn!(
                    "[server].auth_secret is a shipped placeholder; it only guards a \
                     loopback/socket bind — set a real secret before exposing the API \
                     beyond this host"
                );
                Some(secret)
            }
            EffectiveAuthSecret::Ephemeral(secret) => {
                tracing::warn!(
                    "[server].auth_secret is a public placeholder (CHANGE-ME-…); it no \
                     longer authenticates anything on this non-loopback bind. Generated \
                     an ephemeral admin secret instead — printed here once and persisted \
                     at data/auth_secret.generated (stable across restarts): {secret}"
                );
                Some(secret)
            }
        };
        c
    };

    if !paths.config_file.exists() {
        tracing::warn!("Config file not found, using defaults");
    } else if server_config
        .server
        .auth_secret
        .as_deref()
        .is_some_and(|s| {
            !s.trim().is_empty() && !common::auth_secret::is_placeholder_auth_secret(s)
        })
    {
        warn_if_config_world_readable(&paths.config_file).await;
    }

    // Install the settings store with the fully resolved base config (auth
    // secret resolved, storage paths absolute) and re-apply overrides.
    settings_store.set_base_config(server_config.clone());
    let runtime_config = settings_store.effective_config();
    crate::settings::install(settings_store);

    // 4. Load persisted runtime snapshot
    let initial_state = match store::load_with_recovery(&storage.data_file).await {
        Ok(s) => s,
        Err(e) => {
            // Unrecoverable error: log fatal and exit
            tracing::error!("FATAL: Configuration corruption detected!");
            tracing::error!("Error: {}", e);
            tracing::error!("System will NOT start to prevent data loss.");
            return Err(e); // abort bootstrap
        }
    };
    let initial_programs = initial_state.programs;
    let initial_stopped = initial_state.stopped_by_user;
    if !initial_stopped.is_empty() {
        tracing::info!(
            "Restoring {} held-stopped program(s) from previous session",
            initial_stopped.len()
        );
    }

    // 4b. Open the SQLite-backed event history store (auxiliary; never fatal).
    let event_db = match crate::event_db::EventDb::open(&storage.events_file).await {
        Ok(db) => db,
        Err(e) => {
            tracing::error!(
                "Failed to open events database at {}: {} — event history disabled",
                storage.events_file.display(),
                e
            );
            return Err(e);
        }
    };

    let (log_tx, _) = broadcast::channel(100);
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
    let (tx, rx) = mpsc::channel(2048);

    // Build log-level reload callback (shared with runtime settings updates)
    let log_reloader: std::sync::Arc<dyn Fn(String) -> anyhow::Result<()> + Send + Sync> =
        std::sync::Arc::new(move |new_level: String| -> anyhow::Result<()> {
            let new_filter = EnvFilter::new(new_level);
            reload_handle.reload(new_filter)?;
            Ok(())
        });
    crate::settings::install_log_reloader(log_reloader.clone());

    let mut paths = paths;
    paths.state_file = storage.data_file.clone();
    paths.log_dir = storage.log_dir.clone();
    // Keep the auth store beside the resolved snapshot instead of a hard-coded
    // data/ directory (custom [storage] layouts move the whole instance data).
    paths.auth_db_file = common::auth_db_path(&root, &storage.data_file);

    // 5. Init Manager (core actor)
    let log_reloader_for_manager = log_reloader.clone();
    let manager = Manager::new(
        runtime_config.clone(),
        paths.config_file.clone(),
        Box::new(move |level: String| log_reloader_for_manager(level)),
        rx,
        tx.clone(),
        initial_programs,
        initial_stopped,
        log_tx.clone(),
        extension,
        event_db,
    )?;
    let manager_handle = ManagerHandle::new(tx.clone());

    tokio::spawn(async move {
        manager.run().await;
    });

    Ok(SystemCore {
        config: runtime_config,
        manager_handle,
        log_tx,
        shutdown_tx,
        shutdown_rx,
        paths,
        auth_secret_source,
        _log_guard: Some(guard), // main must hold guard
    })
}

/// When `[server].auth_secret` is set, conf/super.toml holds a live credential —
/// warn if the file is group/world-readable (prefer `chmod 600`).
///
/// The bit tests live in `common::sensitive_file` so `super doctor` reports the
/// same thing the daemon warns about.
async fn warn_if_config_world_readable(path: &std::path::Path) {
    match common::sensitive_file::inspect(path, common::sensitive_file::PathKind::Secret) {
        Ok(Some(finding)) => {
            tracing::warn!(
                config = %finding.path.display(),
                mode = format!("0{:03o}", finding.mode),
                reason = %finding.reason,
                "[server].auth_secret is set but conf/super.toml is {}; run `{}`",
                finding.reason,
                finding.hint
            );
        }
        Ok(None) => {}
        Err(e) => {
            tracing::debug!(
                config = %path.display(),
                error = %e,
                "could not stat config for auth_secret permission check"
            );
        }
    }
}

/// reqwest redirect policy that re-validates every hop against the outbound
/// URL policy. `validate_outbound_url` only sees the first hop, so without
/// this a public URL that 302-redirects to loopback or cloud metadata would
/// bypass the check while the HTTP client still connects. The hop cap
/// matches reqwest's default `limited(10)`.
pub fn outbound_redirect_policy(
    policy: common::security::FetchUrlPolicy,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > 10 {
            return attempt.error("too many redirects");
        }
        match common::security::validate_outbound_url(attempt.url().as_str(), policy) {
            Ok(()) => attempt.follow(),
            Err(e) => attempt.error(anyhow::anyhow!("redirect target rejected: {e}")),
        }
    })
}
