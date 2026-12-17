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

async fn test_manager() -> (Manager, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let mut config = ServerConfig::default();
    config.storage.data_file = temp.path().join("data/snapshot.json");
    config.storage.log_dir = temp.path().join("logs");
    config.storage.events_file = temp.path().join("data/events.db");

    let (log_tx, _) = broadcast::channel(16);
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
    (manager, temp)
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
    let (mut manager, _temp) = test_manager().await;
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
    let (mut manager, _temp) = test_manager().await;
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
