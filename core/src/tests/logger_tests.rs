use super::*;
use std::time::Duration;

/// Regression: when the log file cannot be set up (here: the log dir path
/// is occupied by a regular file so `create_dir_all` fails), the consumer
/// must keep draining the child's pipe instead of returning and closing
/// the read end. The child writes 64 KiB then drops a marker file; with
/// the read end closed the child's writes fail (EPIPE — Rust children run
/// with SIGPIPE ignored) and the marker never appears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consumer_survives_unopenable_log_file_and_keeps_draining() {
    use tokio::process::Command;

    let dir = tempfile::tempdir().unwrap();
    // Occupy the would-be log dir path with a regular file.
    let blocked = dir.path().join("logs");
    std::fs::write(&blocked, b"not a directory").unwrap();

    let marker = dir.path().join("drained.marker");
    let mut child = Command::new("sh")
        .arg("-c")
        // 512 KiB > the 64 KiB pipe buffer: with the read end closed,
        // dd hits EPIPE partway and never reaches the marker.
        .arg(format!(
            "dd if=/dev/zero bs=1024 count=512 2>/dev/null && echo ok > {}",
            marker.display()
        ))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn dd child");

    let stdout = child.stdout.take().expect("piped stdout");
    let config = LogConfig {
        log_dir: blocked.clone(),
        max_size: 1024 * 1024,
        backups: 1,
        driver: LogDriver::File,
        program_name: "piped".into(),
        max_line_bytes: 8192,
        timestamp: LogTimestamp::None,
        custom_path: None,
    };
    let (tx, _rx) = tokio::sync::broadcast::channel::<WsMessage>(16);
    spawn_log_consumer(uuid::Uuid::new_v4(), LogSource::Stdout, stdout, config, tx);

    // The consumer must drain all 512 KiB so dd completes and drops the
    // marker. If the consumer abandoned the pipe, dd dies on EPIPE and
    // the marker never appears.
    let wait = async {
        loop {
            if marker.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(15), wait)
        .await
        .expect("consumer abandoned the pipe: dd never completed within 15s");

    let _ = child.kill().await;
}

/// Regression: `max_backups = 0` must truncate the active log at the size
/// threshold (supervisord semantics) instead of silently skipping
/// rotation. The old no-op rotate reset the size counter while the file
/// kept growing without bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn zero_backups_truncates_instead_of_unbounded_growth() {
    let dir = tempfile::tempdir().unwrap();
    let log_path = dir.path().join("chatty.out");
    let config = LogConfig {
        log_dir: dir.path().to_path_buf(),
        max_size: 128,
        backups: 0,
        driver: LogDriver::File,
        program_name: "chatty".into(),
        max_line_bytes: 8192,
        timestamp: LogTimestamp::None,
        custom_path: Some(log_path.clone()),
    };
    let (tx, _rx) = tokio::sync::broadcast::channel::<WsMessage>(16);

    let (mut client, server) = tokio::io::duplex(1024);
    spawn_log_consumer(uuid::Uuid::new_v4(), LogSource::Stdout, server, config, tx);

    // 64 KiB against a 128-byte threshold: without truncation the file
    // ends up at the full 64 KiB; with truncation it stays bounded.
    let payload = "y".repeat(64 * 1024);
    {
        use tokio::io::AsyncWriteExt;
        client.write_all(payload.as_bytes()).await.unwrap();
        client.shutdown().await.unwrap();
    }
    // Give the consumer a moment to flush the EOF tail.
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Steady state: the size counter resets after truncation, so at most
    // two 8 KiB read chunks can sit in the file between truncations.
    let size = std::fs::metadata(&log_path).unwrap().len();
    assert!(
        size <= 128 + 2 * 8192,
        "log grew unbounded with backups=0: {size} bytes (expected <= {})",
        128 + 2 * 8192
    );
    assert!(
        (size as usize) < payload.len(),
        "file holds the full payload ({size} bytes) — truncation never ran"
    );
}
