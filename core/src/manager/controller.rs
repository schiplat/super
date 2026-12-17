use nix::sys::signal::{self, Signal};
use nix::unistd::Pid;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::config::ServerConfig;
use crate::extension::Extension;
use crate::health;
use crate::logger;
use crate::manager::command::Command;
use crate::manager::registry::{ProcessRegistry, RuntimeState};
use crate::manager::tracker::FlappingTracker;
use crate::monitor::ResourceMonitor;
use crate::process;
use common::{ProcessStatus, ProgramConfig, SystemEvent, WsMessage};

#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;

/// Deferred spawn state for a program whose `pre_start` hook is running in
/// its own task. The hook task reports back with `Command::PreStartHookDone`;
/// [`LifecycleController::finish_pre_start`] re-enters the actor and resumes
/// from `spawn_after_pre_start`.
struct PendingPreStart {
    token: u64,
    retry_count: u32,
    config: ProgramConfig,
    extra_envs: Option<HashMap<String, String>>,
    stdout_log_config: logger::LogConfig,
    stderr_log_config: logger::LogConfig,
}

/// Lifecycle controller: spawn, stop, and signal logic.
pub struct LifecycleController {
    // Core dependencies
    pub config: ServerConfig,
    pub tx_self: mpsc::Sender<Command>,
    pub log_tx: broadcast::Sender<WsMessage>,
    pub extension: Arc<dyn Extension>,

    // External component references
    pub monitor: Arc<ResourceMonitor>,

    /// Persisted event-history writer (same queue as the manager), so
    /// startup failures (spawn / pre-start hook / extension) land in
    /// `super events` and the UI Events timeline, not only in hooks/notify.
    pub event_tx: mpsc::Sender<common::ProgramEventRecord>,

    // Internal flapping tracker
    pub tracker: FlappingTracker,

    /// In-flight `pre_start` hooks (per program, token-disambiguated for
    /// overlapping cron instances).
    pending_pre_start: HashMap<Uuid, Vec<PendingPreStart>>,
    /// Programs waiting for their `pre_stop` hook before stop signals are sent;
    /// value is the `force` flag captured by `stop_program`.
    pending_pre_stop: HashMap<Uuid, bool>,
    next_hook_token: u64,
}

impl LifecycleController {
    pub fn new(
        config: ServerConfig,
        tx_self: mpsc::Sender<Command>,
        log_tx: broadcast::Sender<WsMessage>,
        extension: Arc<dyn Extension>,
        monitor: Arc<ResourceMonitor>,
        event_tx: mpsc::Sender<common::ProgramEventRecord>,
    ) -> Self {
        Self {
            config,
            tx_self,
            log_tx,
            extension,
            monitor,
            event_tx,
            tracker: FlappingTracker::new(),
            pending_pre_start: HashMap::new(),
            pending_pre_stop: HashMap::new(),
            next_hook_token: 0,
        }
    }

    /// Number of `pre_start` hooks currently running for a program.
    pub fn pending_pre_start_count(&self, id: &Uuid) -> usize {
        self.pending_pre_start.get(id).map_or(0, |v| v.len())
    }

    /// Cancel every in-flight `pre_start` hook for a program. The hook task
    /// still finishes (bounded by the hook timeout), but its continuation is
    /// dropped because the pending entry is gone.
    pub fn cancel_pending_pre_start(&mut self, id: &Uuid) -> bool {
        self.pending_pre_start
            .remove(id)
            .is_some_and(|v| !v.is_empty())
    }

    /// Cancel every in-flight `pre_start` hook (daemon shutdown).
    pub fn cancel_all_pending_pre_start(&mut self) {
        self.pending_pre_start.clear();
    }

    /// Number of programs waiting on an offloaded `pre_stop` hook.
    pub fn pending_pre_stop_count(&self) -> usize {
        self.pending_pre_stop.len()
    }

    fn take_pending_pre_start(&mut self, id: Uuid, token: u64) -> Option<PendingPreStart> {
        let entries = self.pending_pre_start.get_mut(&id)?;
        let pos = entries.iter().position(|p| p.token == token)?;
        let pending = entries.remove(pos);
        if entries.is_empty() {
            self.pending_pre_start.remove(&id);
        }
        Some(pending)
    }

    /// Persist a per-program lifecycle event into the event history.
    fn record_event(&self, id: Uuid, name: &str, event: &str, msg: String) {
        let now_ms = chrono::Utc::now().timestamp_millis() as u64;
        let record = common::ProgramEventRecord {
            ts: now_ms / 1000,
            ts_ms: now_ms,
            program_id: Some(id),
            program_name: Some(name.to_string()),
            event: event.to_string(),
            exit_code: None,
            signal: None,
            retry_count: None,
            duration_secs: None,
            msg,
        };
        let _ = self.event_tx.try_send(record);
    }

    /// Delay before the synthetic "Healthy" signal when no live probe is configured.
    ///
    /// During an OTA WAL (`restore_path` set), wait at least `startsecs` (floor 1s)
    /// so a crash-on-start bad binary can exit before auto-commit. Normal starts
    /// keep the historical ~100ms UI/deps delay.
    fn no_probe_healthy_delay(config: &ProgramConfig) -> (bool, std::time::Duration) {
        if config.restore_path.is_some() {
            let secs = (config.startsecs as u64).max(1);
            (false, std::time::Duration::from_secs(secs))
        } else {
            (true, std::time::Duration::from_millis(100))
        }
    }

    // Core spawn logic.
    // Registry is borrowed for state read/write with clear ownership.
    pub async fn spawn_program(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
        retry_count: u32,
    ) -> anyhow::Result<()> {
        // 1. Basic checks
        let config = registry
            .programs
            .get(&id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Program not found"))?;

        // Scheduled tasks with `max_concurrent > 1` may run several instances
        // at once; everything else allows a single running instance. An
        // in-flight `pre_start` hook reserves its slot too.
        let max_concurrent = config.max_concurrent_eff() as usize;
        let pending_starts = self.pending_pre_start_count(&id);
        if registry.running_count(&id) + pending_starts >= max_concurrent {
            let msg = if config.cron.is_some() {
                format!(
                    "Program is already running at max_concurrent={}",
                    config.max_concurrent_eff()
                )
            } else if pending_starts > 0 {
                "Program is already starting".to_string()
            } else {
                "Program is already running".to_string()
            };
            return Err(anyhow::anyhow!(msg));
        }

        let program_name = config.name.clone();

        // 2. Dependency check FIRST — a start denied because dependencies are not
        //    ready is NOT a start attempt. The flapping tracker used to be fed
        //    before this gate, so every Waiting→spawn retry (one per dependency
        //    health transition) was recorded as a "start" and could Fatal a
        //    perfectly healthy program seconds later once its dependencies
        //    became ready.
        if !config.depends_on.is_empty() {
            let mut all_ready = true;
            let mut missing_deps = Vec::new();
            // Dangling references get a more specific config-error message.
            let mut dangling_msgs = Vec::new();
            // Dependencies that exist, are idle, and opted into auto-start.
            let mut auto_start_deps = Vec::new();

            for dep_name in &config.depends_on {
                // Look up dependency service ID in registry
                let dep_id = registry
                    .programs
                    .iter()
                    .find(|(_, cfg)| &cfg.name == dep_name)
                    .map(|(id, _)| *id);

                match dep_id {
                    Some(did) => {
                        if let Some(state) = registry.get_running(&did) {
                            if !state.is_healthy {
                                all_ready = false;
                                missing_deps.push(format!("{} (Not Healthy)", dep_name));
                            }
                        } else {
                            all_ready = false;
                            missing_deps.push(format!("{} (Not Running)", dep_name));
                            // A missing dependency is auto-started through the
                            // normal spawn path, unless it is already busy in
                            // its own lifecycle (waiting/restarting/crashed) —
                            // that also breaks dependency cycles (A -> B,
                            // B -> A) from re-triggering this program — or the
                            // operator explicitly stopped it (`super stop`).
                            // Held-stopped dependencies are never pulled back
                            // up behind the operator's back.
                            let idle = !registry.waiting.contains(&did)
                                && !registry.restarting.contains(&did)
                                && !registry.crashed.contains(&did);
                            if idle && !registry.stopped_by_user.contains(&did) {
                                auto_start_deps.push(did);
                            }
                        }
                    }
                    None => {
                        all_ready = false;
                        missing_deps.push(format!("{} (Missing)", dep_name));
                        // A dangling reference is a config error, not a timing
                        // problem: nothing will ever bring it up. Keep WAITING
                        // (recoverable — creating the missing service later
                        // triggers CheckWaitingQueue), but surface it loudly
                        // instead of the silent info used for Not Running.
                        let msg = format!(
                            "Dependency '{dep_name}' not found (config error) — staying WAITING until the service is created"
                        );
                        tracing::warn!("Program {}: {msg}", config.name);
                        dangling_msgs.push(msg);
                    }
                }
            }

            if !all_ready {
                // Surface WHY the program is WAITING in `last_error` (shown in
                // the UI and `super status`) instead of only logging it.
                let wait_msg = if dangling_msgs.is_empty() {
                    format!("Waiting for dependencies: {}", missing_deps.join(", "))
                } else {
                    dangling_msgs.join("; ")
                };
                registry.startup_errors.insert(id, wait_msg);
                tracing::info!(
                    "Program {} is WAITING. Dependencies not ready: {:?}",
                    config.name,
                    missing_deps
                );
                // Mark ourselves waiting *before* requesting dependency starts so
                // a dependency cycle cannot immediately re-trigger our own start.
                registry.waiting.insert(id);
                let _ = self.log_tx.send(WsMessage::StatusChange {
                    id,
                    status: ProcessStatus::Waiting,
                    name: config.name.clone(),
                });

                // Kick off eligible dependencies. They go through the normal
                // spawn path via `DependencyStart` (autostart untouched); once
                // healthy, the waiting queue re-tries this program.
                for did in auto_start_deps {
                    if registry.is_running(&did) {
                        continue;
                    }
                    tracing::info!("Program {} auto-starting dependency {}", config.name, did);
                    let _ = self
                        .tx_self
                        .send(Command::DependencyStart { id: did })
                        .await;
                }
                return Ok(());
            }
        }

        // 3. Flapping detection — only for long-running services, and only past
        //    the dependency gate (see step 2): this point is reached exclusively
        //    when a real spawn attempt is about to happen. Cron jobs are one-shot
        //    scheduled tasks: they exit and re-trigger on the next tick by
        //    design, so restart-loop detection does not apply (and would otherwise
        //    permanently disable short-interval schedules via `autostart = false`).
        if config.cron.is_none() {
            // Record start time
            self.tracker
                .record_start(id, self.config.server.flapping_threshold);

            // Check for rapid restarts within the window
            if self.tracker.is_flapping(
                id,
                self.config.server.flapping_window,
                self.config.server.flapping_threshold,
            ) {
                tracing::error!(
                    "FLAPPING DETECTED for {}! Restarted too frequently.",
                    program_name
                );

                // Mark state as Fatal
                registry.restarting.remove(&id);
                registry.waiting.remove(&id);
                registry.crashed.insert(id);

                if let Some(cfg) = registry.programs.get_mut(&id) {
                    cfg.autostart = false;
                    cfg.updated_at = chrono::Utc::now().timestamp() as u64;
                }

                // Record flapping error so the UI shows a reason, not just Fatal
                let err_msg = format!(
                    "FLAPPING DETECTED: Restarted too frequently in {}s.",
                    self.config.server.flapping_window
                );
                registry.startup_errors.insert(id, err_msg.clone());
                self.record_event(id, &program_name, "process_fatal", err_msg.clone());

                registry.mark_dirty();

                let _ = self.log_tx.send(WsMessage::StatusChange {
                    id,
                    status: ProcessStatus::Fatal,
                    name: program_name.clone(),
                });

                // Extension Event
                let event = SystemEvent::ProcessFatal {
                    program_id: id,
                    program_name: program_name.clone(),
                    pid: None,
                    uptime_secs: 0,
                    exit_code: None,
                    signal: None,
                    msg: format!(
                        "FLAPPING DETECTED: Restarted too frequently in {}s.",
                        self.config.server.flapping_window
                    ),
                    log_tail: None,
                };
                crate::event_hooks::emit(&self.extension, &self.config.event_hooks, event);

                return Err(anyhow::anyhow!("Program flapping detected"));
            }
        }

        // 4. Prepare for start
        registry.restarting.remove(&id);
        registry.waiting.remove(&id);
        registry.crashed.remove(&id);
        registry.startup_errors.remove(&id);

        // Resolve custom log paths BEFORE spawning anything: a failure here
        // must abort the start cleanly instead of leaving a running child with
        // no registry entry / exit watcher (or an unmanaged process).
        let base_log_config = logger::LogConfig {
            log_dir: self.config.storage.log_dir.clone(),
            max_size: self.config.child_logging.max_size_mb * 1024 * 1024,
            backups: self.config.child_logging.max_backups,
            driver: self.config.child_logging.driver.clone(),
            program_name: config.name.clone(),
            max_line_bytes: (self.config.child_logging.max_line_size_kb * 1024) as usize,
            timestamp: self.config.child_logging.timestamp,
            custom_path: None,
        };

        let mut stdout_log_config = base_log_config.clone();
        stdout_log_config.custom_path = match config.stdout_logfile.as_deref() {
            None => None,
            Some(path) => Some(common::resolve_confined_log_path(
                &self.config.storage.log_dir,
                path,
            )?),
        };
        let mut stderr_log_config = base_log_config;
        stderr_log_config.custom_path = match config.stderr_logfile.as_deref() {
            None => None,
            Some(path) => Some(common::resolve_confined_log_path(
                &self.config.storage.log_dir,
                path,
            )?),
        };

        // 5. [Hook] Before Start (Extension)
        // Run the plugin callback on the blocking pool (same as after_start /
        // after_stop) instead of directly on an async worker thread.
        let before_start_result = {
            let ext = self.extension.clone();
            let cfg_clone = config.clone();
            tokio::task::spawn_blocking(move || ext.before_start(id, &cfg_clone)).await
        };
        let extra_envs_from_ext = match before_start_result {
            Ok(Ok(envs)) => envs,
            Ok(Err(e)) => {
                let err_msg = format!("Extension blocked start: {}", e);
                tracing::error!("{}", err_msg);
                registry.startup_errors.insert(id, err_msg.clone());
                registry.crashed.insert(id);
                self.record_event(id, &config.name, "process_fatal", err_msg.clone());

                let _ = self.log_tx.send(WsMessage::StatusChange {
                    id,
                    status: ProcessStatus::Fatal,
                    name: config.name.clone(),
                });

                let event = SystemEvent::ProcessFatal {
                    program_id: id,
                    program_name: config.name.clone(),
                    pid: None,
                    uptime_secs: 0,
                    exit_code: None,
                    signal: None,
                    msg: err_msg,
                    log_tail: None,
                };
                crate::event_hooks::emit(&self.extension, &self.config.event_hooks, event);

                return Err(anyhow::anyhow!("Extension blocked start"));
            }
            Err(e) => {
                let err_msg = format!("Extension panicked during before_start: {}", e);
                tracing::error!("{}", err_msg);
                registry.startup_errors.insert(id, err_msg.clone());
                registry.crashed.insert(id);
                self.record_event(id, &config.name, "process_fatal", err_msg.clone());

                let _ = self.log_tx.send(WsMessage::StatusChange {
                    id,
                    status: ProcessStatus::Fatal,
                    name: config.name.clone(),
                });

                let event = SystemEvent::ProcessFatal {
                    program_id: id,
                    program_name: config.name.clone(),
                    pid: None,
                    uptime_secs: 0,
                    exit_code: None,
                    signal: None,
                    msg: err_msg,
                    log_tail: None,
                };
                crate::event_hooks::emit(&self.extension, &self.config.event_hooks, event);

                return Err(anyhow::anyhow!("Extension panicked during before_start"));
            }
        };

        // 6. [Hook] Pre-Start Script (Shell)
        // Run the hook in its own task so a slow script does not stall the
        // manager actor (the hook itself is bounded by the hook timeout).
        // `finish_pre_start` resumes the spawn when the hook reports back.
        if let Some(cmd) = &config.hooks.pre_start {
            let hook_cmd = cmd.clone();
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Starting,
                name: config.name.clone(),
            });
            let mut envs = self.build_context(id, &config, None, None, None);
            if let Some(ext) = &extra_envs_from_ext {
                envs.extend(ext.clone());
            }

            let token = self.next_hook_token;
            self.next_hook_token = self.next_hook_token.wrapping_add(1);
            self.pending_pre_start
                .entry(id)
                .or_default()
                .push(PendingPreStart {
                    token,
                    retry_count,
                    config,
                    extra_envs: extra_envs_from_ext,
                    stdout_log_config,
                    stderr_log_config,
                });

            let tx = self.tx_self.clone();
            tokio::spawn(async move {
                use crate::hooks;
                let ok = matches!(hooks::run_hook(&hook_cmd, &envs).await, Ok(true));
                let _ = tx.send(Command::PreStartHookDone { id, token, ok }).await;
            });
            return Ok(());
        }

        let pending = PendingPreStart {
            token: 0,
            retry_count,
            config,
            extra_envs: extra_envs_from_ext,
            stdout_log_config,
            stderr_log_config,
        };
        self.spawn_after_pre_start(registry, id, pending).await
    }

    /// Finish the `pre_start` hook of a deferred spawn. Runs on the actor:
    /// either reports the hook failure (marking the program Fatal) or resumes
    /// the spawn with the state captured before the hook was offloaded.
    pub async fn finish_pre_start(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
        token: u64,
        ok: bool,
    ) -> anyhow::Result<()> {
        let pending = self
            .take_pending_pre_start(id, token)
            .ok_or_else(|| anyhow::anyhow!("Program start was cancelled"))?;
        let config = pending.config.clone();

        if !ok {
            tracing::error!("Pre-start hook failed for {}. Aborting start.", config.name);
            registry.crashed.insert(id);
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Fatal,
                name: config.name.clone(),
            });
            registry
                .startup_errors
                .insert(id, "Pre-start hook failed".to_string());
            self.record_event(
                id,
                &config.name,
                "process_fatal",
                "Pre-start hook failed".to_string(),
            );

            let event = SystemEvent::ProcessFatal {
                program_id: id,
                program_name: config.name.clone(),
                pid: None,
                uptime_secs: 0,
                exit_code: None,
                signal: None,
                msg: "Pre-start hook failed".to_string(),
                log_tail: None,
            };
            crate::event_hooks::emit(&self.extension, &self.config.event_hooks, event);
            return Err(anyhow::anyhow!("Pre-start hook failed"));
        }

        if !registry.programs.contains_key(&id) {
            return Err(anyhow::anyhow!(
                "Program was removed before start completed"
            ));
        }
        if registry.stopped_by_user.contains(&id) {
            return Err(anyhow::anyhow!(
                "Program was stopped before start completed"
            ));
        }

        tracing::info!("Pre-start hook passed for {}", config.name);
        self.spawn_after_pre_start(registry, id, pending).await
    }

    /// Resume a spawn once its `pre_start` hook has passed (or when no hook is
    /// configured). Runs the process-spawn and registration steps.
    async fn spawn_after_pre_start(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
        pending: PendingPreStart,
    ) -> anyhow::Result<()> {
        let PendingPreStart {
            token: _,
            retry_count,
            config,
            extra_envs: extra_envs_from_ext,
            stdout_log_config,
            stderr_log_config,
        } = pending;

        tracing::info!("Starting program: {} (Retry: {})", config.name, retry_count);
        let _ = self.log_tx.send(WsMessage::StatusChange {
            id,
            status: ProcessStatus::Running,
            name: config.name.clone(),
        });

        // 7. Spawn Process
        let mut proc_envs = self.build_context(id, &config, None, None, None);
        if let Some(ext) = extra_envs_from_ext {
            proc_envs.extend(ext);
        }

        let mut child = match process::spawn_process(&config, &proc_envs) {
            Ok(c) => c,
            Err(e) => {
                let err_msg = format!("Spawn failed: {}", e);
                tracing::error!("Program {} failed to spawn: {}", config.name, err_msg);
                registry.startup_errors.insert(id, err_msg.clone());
                registry.crashed.insert(id);
                self.record_event(id, &config.name, "process_fatal", err_msg.clone());

                let _ = self.log_tx.send(WsMessage::StatusChange {
                    id,
                    status: ProcessStatus::Fatal,
                    name: config.name.clone(),
                });

                let event = SystemEvent::ProcessFatal {
                    program_id: id,
                    program_name: config.name.clone(),
                    pid: None,
                    uptime_secs: 0,
                    exit_code: None,
                    signal: None,
                    msg: err_msg,
                    log_tail: None,
                };
                crate::event_hooks::emit(&self.extension, &self.config.event_hooks, event);

                return Err(anyhow::anyhow!("Spawn process failed"));
            }
        };

        let pid = child
            .id()
            .ok_or_else(|| anyhow::anyhow!("Failed to get PID"))?;

        // 8. [Hook] After Start (Extension - Strict Policy)
        // Key logic: if cgroup/resource limits fail to apply, kill the process immediately
        let hook_result = {
            let ext = self.extension.clone();
            let cfg_clone = config.clone();
            tokio::task::spawn_blocking(move || ext.after_start(id, pid, &cfg_clone)).await
        };

        match hook_result {
            Ok(Err(e)) => {
                let err_msg = format!("Extension failed (Strict Policy): {}", e);
                tracing::error!("{}", err_msg);

                // Fail Secure: Kill Immediately
                let _ = child.start_kill();
                let _ = child.wait().await;

                registry.startup_errors.insert(id, err_msg.clone());
                registry.crashed.insert(id);
                self.record_event(id, &config.name, "process_fatal", err_msg.clone());

                let _ = self.log_tx.send(WsMessage::StatusChange {
                    id,
                    status: ProcessStatus::Fatal,
                    name: config.name.clone(),
                });

                let event = SystemEvent::ProcessFatal {
                    program_id: id,
                    program_name: config.name.clone(),
                    pid: None,
                    uptime_secs: 0,
                    exit_code: None,
                    signal: None,
                    msg: err_msg,
                    log_tail: None,
                };
                crate::event_hooks::emit(&self.extension, &self.config.event_hooks, event);

                return Err(anyhow::anyhow!("Extension blocked startup (Strict Policy)"));
            }
            Err(e) => {
                let err_msg = format!("Extension panic during startup: {}", e);
                tracing::error!("{}", err_msg);
                let _ = child.start_kill();
                let _ = child.wait().await;
                registry.crashed.insert(id);
                registry.startup_errors.insert(id, err_msg.clone());
                self.record_event(id, &config.name, "process_fatal", err_msg);
                return Err(anyhow::anyhow!("Extension panic during startup"));
            }
            Ok(Ok(_)) => {
                tracing::debug!(
                    "Extension after_start executed for {} (PID: {})",
                    config.name,
                    pid
                );
            }
        }

        // 9. Monitor Watch
        self.monitor.watch(id, pid);

        // 10. [Event] Started
        crate::event_hooks::emit(
            &self.extension,
            &self.config.event_hooks,
            SystemEvent::ProcessStarted {
                program_id: id,
                program_name: config.name.clone(),
                pid,
            },
        );
        self.record_event(
            id,
            &config.name,
            "process_started",
            format!("Process started (PID {pid})"),
        );

        // 11. [Hook] Post-Start (Script)
        if let Some(cmd) = &config.hooks.post_start {
            let envs = self.build_context(id, &config, Some(pid), None, None);
            let cmd_clone = cmd.clone();
            tokio::spawn(async move {
                use crate::hooks;
                let _ = hooks::run_hook(&cmd_clone, &envs).await;
            });
        }

        // 12. Health Check
        let mut health_task = None;
        let mut is_healthy = false;

        if let Some(check_config) = &config.health_check {
            if check_config.is_enabled() {
                let tx = self.tx_self.clone();
                let check = check_config.clone();
                // Read tuning before entering the async block (they are cheap).
                let interval = check.interval_secs().max(1);
                let start_period = check.start_period_secs();
                let max_failures = check.max_failures();

                // Start background health check task
                health_task = Some(tokio::spawn(async move {
                    // Grace semantics: probes start immediately, but failures
                    // inside the `start_period_secs` window do not count
                    // toward `max_failures`. The first success ends the grace
                    // period early.
                    let started = std::time::Instant::now();
                    let mut consecutive_failures = 0u32;
                    let mut ever_healthy = start_period == 0;
                    loop {
                        let outcome = health::perform_check(&check).await;
                        if outcome.healthy {
                            consecutive_failures = 0;
                            ever_healthy = true;
                        } else {
                            consecutive_failures += 1;
                        }
                        if tx
                            .send(Command::InternalHealthUpdate {
                                id,
                                pid,
                                is_healthy: outcome.healthy,
                                failure_detail: outcome.detail.clone(),
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                        // Auto-restart after `max_failures` consecutive failures
                        // (0 disables). A fresh health task is spawned with the
                        // new process, so this task ends here.
                        let in_grace = !ever_healthy
                            && started.elapsed() < std::time::Duration::from_secs(start_period);
                        if max_failures > 0 && consecutive_failures >= max_failures && !in_grace {
                            let detail = outcome
                                .detail
                                .unwrap_or_else(|| "health check failed".to_string());
                            if tx
                                .send(Command::HealthRestart {
                                    id,
                                    pid,
                                    failure_detail: detail,
                                })
                                .await
                                .is_err()
                            {
                                break;
                            }
                            break;
                        }
                        tokio::time::sleep(tokio::time::Duration::from_secs(interval)).await;
                    }
                }));
            } else {
                // Disabled health check — same dwell rules as "no probe".
                let (healthy_now, delay) = Self::no_probe_healthy_delay(&config);
                is_healthy = healthy_now;
                let tx = self.tx_self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = tx
                        .send(Command::InternalHealthUpdate {
                            id,
                            pid,
                            is_healthy: true,
                            failure_detail: None,
                        })
                        .await;
                });
            }
        } else {
            // No health check configured.
            // Normal starts: mark Healthy quickly (~100ms) for UI/deps.
            // During an OTA WAL (`restore_path` set): wait `startsecs` (min 1s)
            // so an instant-crash bad binary can exit before we auto-commit.
            let (healthy_now, delay) = Self::no_probe_healthy_delay(&config);
            is_healthy = healthy_now;

            let tx = self.tx_self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = tx
                    .send(Command::InternalHealthUpdate {
                        id,
                        pid,
                        is_healthy: true,
                        failure_detail: None,
                    })
                    .await;
            });
        }

        // 13. Record runtime state
        registry.insert_running(
            id,
            RuntimeState {
                pid,
                start_time: chrono::Utc::now().timestamp() as u64,
                retry_count,
                stopping: false,
                restart_requested: false,
                is_healthy,
                health_error: None,
                health_task,
                alert_pending_recovery: retry_count > 0,
                cpu_usage: 0.0,
                mem_usage: 0,
            },
        );

        // 14. Start log capture
        if let Some(stdout) = child.stdout.take() {
            logger::capture_stdout(id, stdout, stdout_log_config, self.log_tx.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            logger::capture_stderr(id, stderr, stderr_log_config, self.log_tx.clone());
        }

        // 15. [Exit Detection] Use child.wait() to detect managed process exit
        let tx = self.tx_self.clone();

        tokio::spawn(async move {
            let wait_result = child.wait().await;
            let (code, signal) = match wait_result {
                Ok(status) => {
                    // `status.code()` is None when the process was terminated by a
                    // signal (e.g. SIGKILL from cgroup OOM or manual kill); expose
                    // the raw signal so the manager can distinguish "killed" exits.
                    let code = status.code();
                    #[cfg(unix)]
                    let signal = status.signal();
                    #[cfg(not(unix))]
                    let signal = None;
                    (code, signal)
                }
                Err(e) => {
                    tracing::error!("Failed to wait on child process: {}", e);
                    (None, None)
                }
            };
            if let Err(e) = tx
                .send(Command::ProcessExited {
                    id,
                    pid,
                    code,
                    signal,
                })
                .await
            {
                tracing::error!("Failed to send ProcessExited for {}: {}", id, e);
            }
        });

        // 16. Trigger dependency scheduling
        if is_healthy {
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Healthy,
                name: config.name.clone(),
            });
            let tx = self.tx_self.clone();
            tokio::spawn(async move {
                let _ = tx.send(Command::CheckWaitingQueue).await;
            });
        }

        Ok(())
    }

    // Helper: build environment variable context
    pub fn build_context(
        &self,
        id: Uuid,
        config: &ProgramConfig,
        pid: Option<u32>,
        exit_code: Option<i32>,
        uptime_secs: Option<u64>,
    ) -> HashMap<String, String> {
        let mut envs = HashMap::new();

        // 1. Load env_file dynamically (if present)
        if let Some(env_file) = &config.env_file {
            if let Ok(iter) = dotenvy::from_path_iter(env_file) {
                // flatten skips Err entries and yields Ok (K, V) pairs
                for (k, v) in iter.flatten() {
                    envs.insert(k, v);
                }
            } else {
                tracing::warn!("Failed to read or parse env_file: {}", env_file);
            }
        }

        // 2. Merge explicit env (higher priority; overrides env_file)
        for (k, v) in &config.env {
            envs.insert(k.clone(), v.clone());
        }

        // 3. Inject built-in system variables
        let hostname = common::resolve_hostname();
        envs.insert("SUPER_HOSTNAME".to_string(), hostname);
        envs.insert("SUPER_ID".to_string(), id.to_string());
        envs.insert("SUPER_NAME".to_string(), config.name.clone());
        if let Some(g) = &config.group {
            envs.insert("SUPER_GROUP".to_string(), g.clone());
        }
        if let Some(p) = pid {
            envs.insert("SUPER_PID".to_string(), p.to_string());
        }
        if let Some(code) = exit_code {
            envs.insert("SUPER_EXIT_CODE".to_string(), code.to_string());
        }
        if let Some(u) = uptime_secs {
            envs.insert("SUPER_UPTIME_SECS".to_string(), u.to_string());
        }

        envs
    }

    // Stop logic
    pub fn stop_timeout(&self, registry: &ProcessRegistry, id: Uuid) -> u64 {
        registry
            .get_config(&id)
            .and_then(|c| c.stopsecs)
            .map(u64::from)
            .unwrap_or(self.config.server.shutdown_timeout)
    }

    /// Gracefully stop one running instance (SIGTERM → `stopsecs` → SIGKILL)
    /// without the manual-stop side effects of [`Self::stop_program`]:
    /// `autostart` stays on, `stopped_by_user` is not set, and flapping
    /// history is kept. Used by the cron overtime sweep so later schedule
    /// ticks keep firing.
    pub fn stop_instance_graceful(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
        target_pid: u32,
    ) -> anyhow::Result<()> {
        let Some(states) = registry.get_running_all_mut(&id) else {
            anyhow::bail!("program {} has no running instances", id);
        };
        let Some(state) = states.iter_mut().find(|s| s.pid == target_pid) else {
            anyhow::bail!("instance {} of program {} is not running", target_pid, id);
        };
        if state.stopping {
            return Ok(()); // already being stopped; do not re-signal
        }
        state.stopping = true;

        tracing::info!(
            "Stopping program group: {} (PGID: {}) [graceful instance stop]",
            id,
            target_pid
        );
        if let Err(e) = signal::kill(Pid::from_raw(-(target_pid as i32)), Signal::SIGTERM) {
            if e == nix::errno::Errno::ESRCH {
                // Already gone: route through the normal exit/reap path.
                let tx = self.tx_self.clone();
                tokio::spawn(async move {
                    let _ = tx
                        .send(Command::ProcessExited {
                            id,
                            pid: target_pid,
                            code: None,
                            signal: None,
                        })
                        .await;
                });
                return Ok(());
            }
            return Err(e.into());
        }

        // Notify UI immediately: Stopping (not stuck on Healthy)
        if let Some(config) = registry.programs.get(&id) {
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Stopping,
                name: config.name.clone(),
            });
        }

        // Escalation watchdog: SIGKILL after the stop grace elapses.
        let tx = self.tx_self.clone();
        let timeout_sec = self.stop_timeout(registry, id);
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(timeout_sec)).await;
            let _ = tx
                .send(Command::CheckTimeoutKill {
                    id,
                    target_pids: vec![target_pid],
                })
                .await;
        });
        Ok(())
    }

    /// Send the stop signal(s), notify the UI (`Stopping`) and arm the SIGKILL
    /// escalation watchdog. Shared by the synchronous stop path and the
    /// deferred `pre_stop` hook continuation.
    async fn signal_stop_instances(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
        force: bool,
        pids: Vec<u32>,
    ) -> anyhow::Result<()> {
        if pids.is_empty() {
            return Ok(());
        }
        for pid in &pids {
            if force {
                tracing::warn!("Force stopping program group: {} (PGID: {})", id, pid);
                if let Err(e) = signal::kill(Pid::from_raw(-(*pid as i32)), Signal::SIGKILL) {
                    // Process not found; already exited — trigger cleanup
                    if e == nix::errno::Errno::ESRCH {
                        tracing::warn!(
                            "Process {} (PGID {}) not found during force stop. Assuming exited.",
                            id,
                            pid
                        );
                        let _ = self
                            .tx_self
                            .send(Command::ProcessExited {
                                id,
                                pid: *pid,
                                code: None,
                                signal: None,
                            })
                            .await;
                        continue;
                    }
                }
            } else {
                tracing::info!("Stopping program group: {} (PGID: {})", id, pid);
                if let Err(e) = signal::kill(Pid::from_raw(-(*pid as i32)), Signal::SIGTERM) {
                    // ESRCH on signal: treat as exited immediately, do not wait for timeout
                    if e == nix::errno::Errno::ESRCH {
                        tracing::warn!(
                            "Process {} (PGID {}) not found during stop. Assuming exited.",
                            id,
                            pid
                        );
                        let _ = self
                            .tx_self
                            .send(Command::ProcessExited {
                                id,
                                pid: *pid,
                                code: None,
                                signal: None,
                            })
                            .await;
                        continue;
                    }
                    return Err(e.into());
                }
            }
        }

        // Notify UI immediately: Stopping (not stuck on Healthy)
        if let Some(config) = registry.programs.get(&id) {
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Stopping,
                name: config.name.clone(),
            });
        }

        // Start timeout watchdog (covers every signalled instance, not just
        // the primary one).
        let tx = self.tx_self.clone();
        let timeout_sec = if force {
            1
        } else {
            self.stop_timeout(registry, id)
        };
        let target_pids = pids;
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(timeout_sec)).await;
            let _ = tx.send(Command::CheckTimeoutKill { id, target_pids }).await;
        });
        Ok(())
    }

    /// Finish the offloaded `pre_stop` hook of a stop request: send the stop
    /// signals to whatever instances are still running.
    pub async fn finish_pre_stop(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
    ) -> anyhow::Result<()> {
        let Some(force) = self.pending_pre_stop.remove(&id) else {
            return Ok(()); // cancelled or escalated to a force stop
        };
        let pids: Vec<u32> = registry
            .get_running_all(&id)
            .iter()
            .map(|s| s.pid)
            .collect();
        if pids.is_empty() {
            return Ok(());
        }
        self.signal_stop_instances(registry, id, force, pids).await
    }

    pub async fn stop_program(
        &mut self,
        registry: &mut ProcessRegistry,
        id: Uuid,
        force: bool,
    ) -> anyhow::Result<()> {
        // On manual stop, clear flapping history for a clean retry
        self.tracker.reset(&id);

        if let Some(conf) = registry.programs.get_mut(&id) {
            conf.autostart = false;
        }
        registry.stopped_by_user.insert(id);
        registry.mark_dirty();

        // Collect every running instance (a scheduled task may have several
        // overlapping instances when `max_concurrent > 1`).
        let running_states: Vec<u32> = registry
            .get_running_all(&id)
            .iter()
            .map(|s| s.pid)
            .collect();

        // Mark all as stopping so exit handling does not auto-restart them.
        if let Some(states) = registry.get_running_all_mut(&id) {
            for state in states.iter_mut() {
                state.stopping = true;
            }
        }

        // A start still waiting on its `pre_start` hook has no runtime state
        // yet: cancel the deferred spawn so it cannot resurrect the program.
        let cancelled_start = self.cancel_pending_pre_start(&id);
        if running_states.is_empty() && cancelled_start {
            let name = registry
                .programs
                .get(&id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Stopped,
                name,
            });
            return Ok(());
        }

        // Case 1: Running
        if let Some(primary_pid) = running_states.first().copied() {
            // [Hook] Pre-Stop — run off-actor; `finish_pre_stop` sends the
            // signals once the hook finishes (bounded by the hook timeout).
            let pre_stop = registry.programs.get(&id).and_then(|config| {
                config
                    .hooks
                    .pre_stop
                    .as_ref()
                    .map(|cmd| (cmd.clone(), config.name.clone()))
            });
            if let Some((cmd, name)) = pre_stop {
                if self.pending_pre_stop.contains_key(&id) {
                    if !force {
                        return Ok(()); // already waiting on pre_stop; do not re-signal
                    }
                    // Force stop escalates immediately: drop the pending hook
                    // and fall through to SIGKILL without waiting for the script.
                    self.pending_pre_stop.remove(&id);
                } else {
                    let envs = match registry.programs.get(&id) {
                        Some(config) => {
                            self.build_context(id, config, Some(primary_pid), None, None)
                        }
                        None => HashMap::new(),
                    };
                    tracing::info!("Executing pre-stop hook for {}", name);
                    self.pending_pre_stop.insert(id, force);
                    let tx = self.tx_self.clone();
                    tokio::spawn(async move {
                        use crate::hooks;
                        let _ = hooks::run_hook(&cmd, &envs).await;
                        let _ = tx.send(Command::PreStopHookDone { id }).await;
                    });
                    return Ok(());
                }
            }

            self.signal_stop_instances(registry, id, force, running_states)
                .await?;
            return Ok(());
        }

        // Case 2: In restart queue (backoff)
        if registry.restarting.remove(&id) {
            tracing::info!("Program {} was waiting to restart. Cancelled by user.", id);
            let name = registry
                .programs
                .get(&id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Stopped,
                name,
            });
            return Ok(());
        }

        // Case 3: Waiting on dependencies
        if registry.waiting.remove(&id) {
            registry.startup_errors.remove(&id);
            tracing::info!(
                "Program {} removed from waiting queue by user stop request.",
                id
            );
            let name = registry
                .programs
                .get(&id)
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let _ = self.log_tx.send(WsMessage::StatusChange {
                id,
                status: ProcessStatus::Stopped,
                name,
            });
            return Ok(());
        }

        Err(anyhow::anyhow!("Program is not running"))
    }
}
