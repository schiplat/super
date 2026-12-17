use common::{CreateProgramRequest, ProcessStatus};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use super_core::ManagerHandle;
use super_core::extension::Extension;
use super_core::manager::Manager;
use tokio::sync::{broadcast, mpsc};

#[path = "test_helpers.rs"]
mod test_helpers;

struct NoopExtension;
impl Extension for NoopExtension {}

async fn setup_manager() -> (ManagerHandle, tempfile::TempDir) {
    let (log_tx, _) = broadcast::channel(100);
    let temp_dir = tempfile::tempdir().unwrap();
    let config = test_helpers::test_server_config(&temp_dir);
    let (cmd_tx, cmd_rx) = mpsc::channel(100);
    let event_db = super_core::event_db::EventDb::open(&config.storage.events_file)
        .await
        .unwrap();
    let manager = Manager::new(
        config,
        temp_dir.path().join("super.toml"),
        Box::new(|_| Ok(())),
        cmd_rx,
        cmd_tx.clone(),
        HashMap::new(),
        HashSet::new(),
        log_tx,
        Box::new(NoopExtension),
        event_db,
    )
    .expect("Manager::new should not fail");
    tokio::spawn(async move {
        manager.run().await;
    });
    (ManagerHandle::new(cmd_tx), temp_dir)
}

async fn wait_state(handle: &ManagerHandle, id: uuid::Uuid, want: ProcessStatus) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let state = handle
            .get_program(id)
            .await
            .map(|p| p.state)
            .unwrap_or(ProcessStatus::Stopped);
        if state == want {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "program {id} never reached {want:?} (currently {state:?})"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A cron job that exits non-zero must settle as `Fatal` in status queries
/// (not `Stopped`), expose a `last_error`, and persist a `process_fatal` row
/// alongside the `cron_exit` row. The next successful tick must recover it
/// back to `Stopped` and clear the error.
#[tokio::test]
async fn cron_failure_marks_fatal_and_records_process_fatal() {
    let (handle, temp_dir) = setup_manager().await;
    let flag = temp_dir.path().join("ran-once");
    let script = format!(
        "if [ ! -f {flag} ]; then touch {flag}; exit 7; fi; exit 0",
        flag = flag.display()
    );

    let ids = handle
        .create_program(CreateProgramRequest {
            name: Some("failing-cron".to_string()),
            command: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), script],
            autostart: true,
            cron: Some("* * * * * *".to_string()),
            ..Default::default()
        })
        .await
        .expect("create failed");
    let id = ids[0];

    // First tick fails with exit code 7 → Fatal.
    wait_state(&handle, id, ProcessStatus::Fatal).await;
    let info = handle.get_program(id).await.expect("get failed");
    let last_error = info
        .last_error
        .expect("cron failure must surface last_error");
    assert!(last_error.contains("Cron job failed"), "{last_error}");

    // Event history must contain both cron_exit(7) and process_fatal.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let events = loop {
        let events = handle.get_program_events(id).await.unwrap_or_default();
        if events.iter().any(|e| e.event == "process_fatal") {
            break events;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "process_fatal event never persisted; got {events:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let cron_exit = events
        .iter()
        .find(|e| e.event == "cron_exit")
        .expect("cron_exit event must exist");
    assert_eq!(cron_exit.exit_code, Some(7));
    let fatal = events
        .iter()
        .find(|e| e.event == "process_fatal")
        .expect("process_fatal event must exist");
    assert_eq!(fatal.exit_code, Some(7));
    assert!(
        fatal.msg.contains("Cron job failed"),
        "unexpected process_fatal msg: {}",
        fatal.msg
    );

    // Second tick exits 0 → Stopped, error cleared, no lingering Fatal.
    wait_state(&handle, id, ProcessStatus::Stopped).await;
    let info = handle.get_program(id).await.expect("get failed");
    assert_eq!(info.state, ProcessStatus::Stopped);
    assert!(info.last_error.is_none(), "{:?}", info.last_error);
}
