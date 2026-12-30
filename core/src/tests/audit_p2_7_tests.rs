use super::*;

fn line(tag: &str) -> Value {
    serde_json::json!({"event": tag})
}

/// Batched writer must keep record order and a continuous hash chain, and
/// flush() must make both critical and non-critical lines durable before
/// the ack returns.
#[test]
fn batched_writer_keeps_order_chain_and_flush_durability() {
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
    for i in 0..200 {
        log.log(line(&format!("e{i}")), None);
    }
    log.log_critical(line("critical-last"), Some("legacy".into()));
    log.flush();

    let recs: Vec<Value> = std::fs::read_to_string(dir.path().join("audit.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(recs.len(), 201);
    for (i, r) in recs.iter().enumerate().take(200) {
        assert_eq!(r["event"], format!("e{i}"));
        // seq is 1-based in this schema (existing tests assert seq == 1
        // for the first record).
        assert_eq!(r["seq"], (i + 1) as u64);
    }
    assert_eq!(recs[200]["event"], "critical-last");
    // Chain intact: every record's prev_hash is the previous record's hash.
    let mut prev = genesis_hash();
    for r in &recs {
        assert_eq!(r["prev_hash"], prev);
        prev = r["hash"].as_str().unwrap().to_string();
    }
}

/// log_critical from inside a tokio multi-thread runtime and from a
/// current-thread runtime must neither panic (block_in_place outside its
/// allowed context) nor deadlock, even when the queue is empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn log_critical_inside_multithread_runtime_is_safe() {
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
    log.log_critical(line("from-async"), None);
    tokio::task::spawn_blocking(move || log.flush())
        .await
        .unwrap();
    let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert!(text.contains("from-async"));
}

#[test]
fn log_critical_inside_current_thread_runtime_does_not_panic() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
    rt.block_on(async {
        // block_in_place is forbidden on the current-thread flavor; the
        // helper must fall back to a plain sleep instead of panicking.
        log.log_critical(line("current-thread"), None);
        log.flush();
    });
    let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert!(text.contains("current-thread"));
}
