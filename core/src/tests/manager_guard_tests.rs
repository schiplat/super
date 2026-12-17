use super::*;
use crate::manager::command::Command;
use crate::manager::registry::RuntimeState;
use std::fs;

fn running_state(pid: u32, is_healthy: bool, stopping: bool) -> RuntimeState {
    RuntimeState {
        pid,
        start_time: 100,
        retry_count: 0,
        stopping,
        restart_requested: false,
        is_healthy,
        health_error: None,
        health_task: None,
        alert_pending_recovery: false,
        cpu_usage: 0.0,
        mem_usage: 0,
    }
}

async fn test_manager() -> (Manager, tempfile::TempDir, broadcast::Receiver<WsMessage>) {
    let temp = tempfile::tempdir().unwrap();
    let mut config = ServerConfig::default();
    config.storage.data_file = temp.path().join("data/snapshot.json");
    config.storage.log_dir = temp.path().join("logs");
    config.storage.events_file = temp.path().join("data/events.db");

    let (log_tx, log_rx) = broadcast::channel(64);
    let (tx, rx) = mpsc::channel(16);
    let event_db = crate::event_db::EventDb::open(&config.storage.events_file)
        .await
        .unwrap();
    let manager = Manager::new(
        config,
        temp.path().join("super.toml"),
        Box::new(|_| Ok(())),
        rx,
        tx,
        HashMap::new(),
        HashSet::new(),
        log_tx,
        Box::new(crate::extension::NoOpExtension),
        event_db,
    )
    .expect("Manager::new should not fail");
    (manager, temp, log_rx)
}

fn add_program(manager: &mut Manager, id: Uuid, name: &str) {
    manager.registry.programs.insert(
        id,
        ProgramConfig {
            name: name.to_string(),
            command: "/bin/true".to_string(),
            ..Default::default()
        },
    );
}

#[test]
fn cron_queue_rejects_batch_that_would_overshoot_cap() {
    let mut queued = 0u32;
    assert!(admit_cron_runs(&mut queued, 3, 2));
    assert_eq!(queued, 2);

    // 2 + 2 = 4 > 3: the whole batch is dropped and the queue is unchanged.
    assert!(!admit_cron_runs(&mut queued, 3, 2));
    assert_eq!(queued, 2);

    assert!(admit_cron_runs(&mut queued, 3, 1));
    assert_eq!(queued, 3);
    assert!(!admit_cron_runs(&mut queued, 3, 1));
    assert_eq!(queued, 3);

    // Zero cap drops every batch.
    let mut zero = 0u32;
    assert!(!admit_cron_runs(&mut zero, 0, 1));
    assert_eq!(zero, 0);
}

#[test]
fn include_pattern_rejects_parent_dir_and_outside_paths() {
    let root = Path::new("/opt/super");
    let canonical = Path::new("/opt/super");

    assert!(resolve_include_pattern(root, canonical, "../outside/*.yaml").is_none());
    assert!(resolve_include_pattern(root, canonical, "conf/../../etc/*.yaml").is_none());
    assert!(resolve_include_pattern(root, canonical, "/opt/super/../outside/*.yaml").is_none());
    assert!(resolve_include_pattern(root, canonical, "/etc/*.yaml").is_none());
    assert!(resolve_include_pattern(root, canonical, "/opt/super2/*.yaml").is_none());

    assert_eq!(
        resolve_include_pattern(root, canonical, "conf/*.yaml").as_deref(),
        Some("/opt/super/conf/*.yaml")
    );
    assert_eq!(
        resolve_include_pattern(root, canonical, "/opt/super/conf/*.yaml").as_deref(),
        Some("/opt/super/conf/*.yaml")
    );
}

#[test]
fn include_entry_rejects_symlink_escape() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root_real = fs::canonicalize(root.path()).unwrap();

    // Regular file inside the root is accepted.
    let inside_file = root.path().join("stack.yaml");
    fs::write(&inside_file, "services: []").unwrap();
    assert!(confined_include_entry(&root_real, &inside_file).is_some());

    let outside_file = outside.path().join("evil.yaml");
    fs::write(&outside_file, "services: []").unwrap();

    #[cfg(unix)]
    {
        // Symlinked file inside the root pointing outside is rejected.
        let link = root.path().join("link.yaml");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();
        assert!(confined_include_entry(&root_real, &link).is_none());

        // Symlinked directory inside the root pointing outside is rejected.
        let link_dir = root.path().join("linkdir");
        std::os::unix::fs::symlink(outside.path(), &link_dir).unwrap();
        assert!(confined_include_entry(&root_real, &link_dir.join("evil.yaml")).is_none());
    }
}

#[tokio::test]
async fn health_update_targets_instance_by_pid() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    add_program(&mut manager, id, "multi");
    manager
        .registry
        .insert_running(id, running_state(101, true, false));
    manager
        .registry
        .insert_running(id, running_state(102, true, false));

    // Secondary instance fails: only its own state is marked unhealthy.
    manager
        .handle_health_update(id, 102, false, Some("boom".to_string()))
        .await;
    {
        let states = manager.registry.get_running_all(&id);
        assert!(states[0].is_healthy, "primary must stay healthy");
        assert!(!states[1].is_healthy, "secondary must be marked unhealthy");
        assert_eq!(states[1].health_error.as_deref(), Some("boom"));
        assert!(states[0].health_error.is_none());
    }

    // A stale update for an unknown PID is ignored entirely.
    manager
        .handle_health_update(id, 999, false, Some("stale".to_string()))
        .await;
    let states = manager.registry.get_running_all(&id);
    assert!(states[0].is_healthy);
    assert!(!states[1].is_healthy);
}

#[tokio::test]
async fn timeout_kill_watchdog_covers_every_target_pid() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    add_program(&mut manager, id, "multi");
    // Use PIDs that cannot exist so the SIGKILL attempt returns ESRCH and the
    // handler takes the force-cleanup path for each target.
    let p1 = 2_000_000_001u32;
    let p2 = 2_000_000_002u32;
    manager
        .registry
        .insert_running(id, running_state(p1, true, true));
    manager
        .registry
        .insert_running(id, running_state(p2, true, true));

    manager
        .handle_command(Command::CheckTimeoutKill {
            id,
            target_pids: vec![p1, p2],
        })
        .await;

    assert!(
        !manager.registry.is_running(&id),
        "all signalled instances must be force-cleaned"
    );
    assert_eq!(manager.registry.running_count(&id), 0);
}

#[tokio::test]
async fn metrics_update_targets_instance_by_pid() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    add_program(&mut manager, id, "multi");
    manager
        .registry
        .insert_running(id, running_state(101, true, false));
    manager
        .registry
        .insert_running(id, running_state(102, true, false));

    let mut metrics = HashMap::new();
    metrics.insert((id, 101u32), (1.5f32, 100u64));
    metrics.insert((id, 102u32), (2.5f32, 250u64));
    manager
        .handle_command(Command::InternalMetricsUpdate { metrics })
        .await;

    let states = manager.registry.get_running_all(&id);
    assert_eq!(states[0].cpu_usage, 1.5);
    assert_eq!(states[0].mem_usage, 100);
    assert_eq!(states[1].cpu_usage, 2.5);
    assert_eq!(states[1].mem_usage, 250);
    assert_eq!(manager.registry.total_metrics(&id), Some((4.0, 350)));
}

#[tokio::test]
async fn pre_start_hook_runs_off_actor_and_resumes_spawn() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    let mut cfg = ProgramConfig {
        name: "hooked".to_string(),
        command: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), "true".to_string()],
        ..Default::default()
    };
    cfg.hooks.pre_start = Some("true".to_string());
    manager.registry.programs.insert(id, cfg);

    let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
    manager
        .handle_command(Command::StartProgram {
            id,
            reply: reply_tx,
        })
        .await;

    // The hook runs in its own task: spawn is deferred and the reply is held.
    assert_eq!(manager.controller.pending_pre_start_count(&id), 1);
    assert!(!manager.registry.is_running(&id));
    assert!(reply_rx.try_recv().is_err());

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut done = false;
    while tokio::time::Instant::now() < deadline {
        match manager.rx.try_recv() {
            Ok(cmd) => {
                let is_done = matches!(cmd, Command::PreStartHookDone { .. });
                manager.handle_command(cmd).await;
                if is_done {
                    done = true;
                    break;
                }
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Err(mpsc::error::TryRecvError::Disconnected) => break,
        }
    }
    assert!(done, "PreStartHookDone should arrive");
    assert_eq!(manager.controller.pending_pre_start_count(&id), 0);
    let start_res = reply_rx.try_recv().expect("start reply");
    assert!(
        start_res.is_ok(),
        "start must succeed after the hook passes: {:?}",
        start_res
    );
    assert!(
        manager.registry.is_running(&id),
        "spawn must resume after the hook passes; last_error={:?}",
        manager.registry.startup_errors.get(&id)
    );
}

#[tokio::test]
async fn pre_start_hook_failure_returns_error_and_marks_fatal() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    let mut cfg = ProgramConfig {
        name: "hooked-fail".to_string(),
        command: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), "true".to_string()],
        ..Default::default()
    };
    cfg.hooks.pre_start = Some("false".to_string());
    manager.registry.programs.insert(id, cfg);

    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    manager
        .handle_command(Command::StartProgram {
            id,
            reply: reply_tx,
        })
        .await;
    assert_eq!(manager.controller.pending_pre_start_count(&id), 1);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut done = false;
    while tokio::time::Instant::now() < deadline {
        match manager.rx.try_recv() {
            Ok(cmd) => {
                let is_done = matches!(cmd, Command::PreStartHookDone { .. });
                manager.handle_command(cmd).await;
                if is_done {
                    done = true;
                    break;
                }
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Err(mpsc::error::TryRecvError::Disconnected) => break,
        }
    }
    assert!(done, "PreStartHookDone should arrive");
    assert_eq!(manager.controller.pending_pre_start_count(&id), 0);
    assert!(manager.registry.crashed.contains(&id));
    let res = reply_rx.await.expect("start reply");
    let err = res.expect_err("failing pre_start must fail the start");
    assert!(err.to_string().contains("Pre-start hook failed"));
}

#[tokio::test]
async fn pre_stop_hook_runs_off_actor_before_signals() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    let mut cfg = ProgramConfig {
        name: "hooked-stop".to_string(),
        command: "/bin/true".to_string(),
        ..Default::default()
    };
    cfg.hooks.pre_stop = Some("true".to_string());
    manager.registry.programs.insert(id, cfg);
    let pid = 2_000_000_010u32;
    manager
        .registry
        .insert_running(id, running_state(pid, true, false));

    let (reply_tx, mut reply_rx) = tokio::sync::oneshot::channel();
    manager
        .handle_command(Command::StopProgram {
            id,
            force: false,
            reply: reply_tx,
        })
        .await;

    // Stop returned before the hook finished: the instance is still
    // registered and the hook is pending.
    assert!(reply_rx.try_recv().expect("stop reply").is_ok());
    assert_eq!(manager.controller.pending_pre_stop_count(), 1);
    assert_eq!(manager.registry.running_count(&id), 1);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline && manager.registry.is_running(&id) {
        match manager.rx.try_recv() {
            Ok(cmd) => manager.handle_command(cmd).await,
            Err(mpsc::error::TryRecvError::Empty) => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Err(mpsc::error::TryRecvError::Disconnected) => break,
        }
    }
    assert_eq!(manager.controller.pending_pre_stop_count(), 0);
    assert!(
        !manager.registry.is_running(&id),
        "signals must be sent after the pre_stop hook"
    );
}

#[tokio::test]
async fn cron_stopping_exit_only_broadcasts_stopped_when_last_sibling_exits() {
    let (mut manager, _temp, mut log_rx) = test_manager().await;
    let id = Uuid::new_v4();
    let cfg = ProgramConfig {
        name: "cron-multi".to_string(),
        command: "/bin/true".to_string(),
        cron: Some("0 * * * * *".to_string()),
        ..Default::default()
    };
    manager.registry.programs.insert(id, cfg);
    let p1 = 2_000_000_021u32;
    let p2 = 2_000_000_022u32;
    manager
        .registry
        .insert_running(id, running_state(p1, true, true));
    manager
        .registry
        .insert_running(id, running_state(p2, true, true));

    manager.handle_exited(id, p1, Some(0), None).await;
    let mut saw_stopped = false;
    while let Ok(msg) = log_rx.try_recv() {
        if matches!(
            msg,
            WsMessage::StatusChange { id: mid, status: ProcessStatus::Stopped, .. } if mid == id
        ) {
            saw_stopped = true;
        }
    }
    assert!(
        !saw_stopped,
        "must not report Stopped while a sibling still runs"
    );

    manager.handle_exited(id, p2, Some(0), None).await;
    while let Ok(msg) = log_rx.try_recv() {
        if matches!(
            msg,
            WsMessage::StatusChange { id: mid, status: ProcessStatus::Stopped, .. } if mid == id
        ) {
            saw_stopped = true;
        }
    }
    assert!(saw_stopped, "last sibling exit must report Stopped");
}

#[tokio::test]
async fn shutdown_waits_for_pre_stop_hooks_before_exit_deadline() {
    let (mut manager, _temp, _log_rx) = test_manager().await;
    manager.config.server.shutdown_timeout = 2;
    let id = Uuid::new_v4();
    let mut cfg = ProgramConfig {
        name: "shutdown-hooked".to_string(),
        command: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), "true".to_string()],
        ..Default::default()
    };
    cfg.hooks.pre_stop = Some("true".to_string());
    manager.registry.programs.insert(id, cfg);
    let pid = 2_000_000_030u32;
    manager
        .registry
        .insert_running(id, running_state(pid, true, false));

    manager.handle_shutdown().await;
    assert!(!manager.registry.is_running(&id));
    assert_eq!(manager.controller.pending_pre_stop_count(), 0);
}
