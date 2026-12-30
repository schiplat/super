use super::*;

fn record(seq: u64, prev: &str, key: Option<&[u8]>, event: &str) -> (String, String) {
    let value = json!({
        "schema": 1,
        "ts": "2026-12-17T00:00:00.000+08:00",
        "event": event,
        "outcome": "success",
    });
    seal_record(seq, prev, key, value)
}

#[test]
fn chain_round_trips_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let key = b"secret-key";
    let mut prev = genesis_hash();
    let mut lines = String::new();
    for seq in 1..=3 {
        let (line, hash) = record(seq, &prev, Some(key), "http.request");
        lines.push_str(&line);
        lines.push('\n');
        prev = hash;
    }
    std::fs::write(dir.path().join("audit.jsonl"), lines).unwrap();

    let report = verify_dir(dir.path(), Some(key));
    assert!(report.ok, "{:?}", report.errors);
    assert_eq!(report.records, 3);
    assert_eq!(report.chained_records, 3);
    assert_eq!(report.head_seq, Some(3));
    assert_eq!(report.head_hash.as_deref(), Some(prev.as_str()));
    assert!(report.hmac_checked);
}

#[test]
fn tampered_record_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let mut prev = genesis_hash();
    let (line1, h1) = record(1, &prev, None, "http.request");
    prev = h1;
    let (line2, _) = record(2, &prev, None, "http.request");
    // Edit line 2's event without recomputing the hash.
    let tampered = line2.replace("http.request", "http.denied");
    std::fs::write(
        dir.path().join("audit.jsonl"),
        format!("{line1}\n{tampered}\n"),
    )
    .unwrap();

    let report = verify_dir(dir.path(), None);
    assert!(!report.ok);
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.reason.contains("hash mismatch")),
        "{:?}",
        report.errors
    );
}

#[test]
fn deleted_record_breaks_chain() {
    let dir = tempfile::tempdir().unwrap();
    let mut prev = genesis_hash();
    let (line1, h1) = record(1, &prev, None, "a");
    prev = h1;
    let (_line2, h2) = record(2, &prev, None, "b");
    prev = h2;
    let (line3, _) = record(3, &prev, None, "c");
    // Drop record 2.
    std::fs::write(
        dir.path().join("audit.jsonl"),
        format!("{line1}\n{line3}\n"),
    )
    .unwrap();

    let report = verify_dir(dir.path(), None);
    assert!(!report.ok);
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.reason.contains("prev_hash mismatch"))
    );
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.reason.contains("seq mismatch"))
    );
}

#[test]
fn missing_hmac_fails_when_key_supplied() {
    let dir = tempfile::tempdir().unwrap();
    let (line, _) = record(1, &genesis_hash(), None, "a");
    std::fs::write(dir.path().join("audit.jsonl"), format!("{line}\n")).unwrap();
    let report = verify_dir(dir.path(), Some(b"k"));
    assert!(!report.ok);
    assert!(report.errors.iter().any(|e| e.reason == "missing hmac"));
    // Without a key the same file is fine.
    assert!(verify_dir(dir.path(), None).ok);
}

#[test]
fn rotated_segments_verify_in_order_and_legacy_prefix_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = r#"{"event":"http.request","schema":1}"#;
    let mut prev = genesis_hash();
    let (line1, h1) = record(1, &prev, None, "a");
    prev = h1;
    let (line2, _) = record(2, &prev, None, "b");
    std::fs::write(
        dir.path().join("audit.jsonl.20261217T000000Z"),
        format!("{legacy}\n{line1}\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("audit.jsonl"), format!("{line2}\n")).unwrap();

    let report = verify_dir(dir.path(), None);
    assert!(report.ok, "{:?}", report.errors);
    assert_eq!(report.files, 2);
    assert_eq!(report.skipped_legacy, 1);
    assert_eq!(report.chained_records, 2);
    assert_eq!(report.head_seq, Some(2));
}

#[test]
fn empty_directory_is_not_ok() {
    let dir = tempfile::tempdir().unwrap();
    let report = verify_dir(dir.path(), None);
    assert!(!report.ok);
    assert!(report.errors[0].reason.contains("no audit.jsonl files"));
}
