use super::*;
use common::{UserContext, UserRole};
use uuid::Uuid;

fn user() -> UserContext {
    UserContext {
        token_id: "tok-1".into(),
        name: "alice".into(),
        role: UserRole::Operator,
    }
}

fn read_records(dir: &Path, file: &str) -> Vec<Value> {
    std::fs::read_to_string(dir.join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("valid jsonl record"))
        .collect()
}

fn http_record_for(path: &str) -> (Value, Option<String>) {
    http_record(&HttpAudit {
        user: Some(&user()),
        credential: Some("token"),
        method: "POST",
        path,
        status: 200,
        ip: Some("10.0.0.1"),
        ua: Some("curl/8"),
        request_id: "req-1",
    })
}

#[test]
fn http_record_is_structured_jsonl_with_legacy_mirror() {
    let (record, legacy) = http_record_for("/api/v1/programs/x/start");
    assert_eq!(record["schema"], 1);
    assert_eq!(record["event"], "http.request");
    assert_eq!(record["outcome"], "success");
    assert_eq!(record["actor"]["id"], "tok-1");
    assert_eq!(record["actor"]["name"], "alice");
    assert_eq!(record["actor"]["role"], "operator");
    assert_eq!(record["actor"]["credential"], "token");
    assert_eq!(record["method"], "POST");
    assert_eq!(record["path"], "/api/v1/programs/x/start");
    assert_eq!(record["status"], 200);
    assert_eq!(record["ip"], "10.0.0.1");
    assert_eq!(record["ua"], "curl/8");
    assert_eq!(record["request_id"], "req-1");
    assert!(record["ts"].as_str().unwrap().contains('T'));
    let legacy = legacy.expect("mutations keep the legacy audit.log line");
    assert!(legacy.contains("User=[alice (Operator)]"));
    assert!(legacy.contains("Action=POST"));
    assert!(legacy.contains("Status=200"));
}

#[test]
fn read_methods_have_no_legacy_line_and_denied_outcome() {
    let rec = HttpAudit {
        user: Some(&user()),
        credential: Some("sso"),
        method: "GET",
        path: "/api/v1/auth/tokens",
        status: 403,
        ip: None,
        ua: None,
        request_id: "req-2",
    };
    let (record, legacy) = http_record(&rec);
    assert_eq!(record["outcome"], "denied");
    assert!(legacy.is_none());
}

#[test]
fn security_record_carries_outcome_and_detail() {
    let rec = SecurityAudit {
        event: "auth.denied",
        outcome: "denied",
        user: Some(&user()),
        credential: Some("token"),
        method: "DELETE",
        path: "/api/v1/auth/tokens/abc",
        status: 403,
        ip: Some("10.0.0.1"),
        ua: None,
        request_id: "req-3",
        detail: Some("role is not allowed to perform that action"),
    };
    let record = security_record(&rec);
    assert_eq!(record["event"], "auth.denied");
    assert_eq!(record["outcome"], "denied");
    assert_eq!(record["actor"]["name"], "alice");
    assert_eq!(record["status"], 403);
    assert_eq!(
        record["detail"],
        "role is not allowed to perform that action"
    );
}

#[test]
fn settings_update_record_carries_actor_and_detail() {
    let record = settings_update_record(
        Some(&user()),
        "logging.log_level: \"info\" -> \"debug\"; audit.retention_days reset (now 90)",
    );
    assert_eq!(record["event"], "settings.updated");
    assert_eq!(record["outcome"], "success");
    assert_eq!(record["actor"]["name"], "alice");
    assert_eq!(record["actor"]["role"], "operator");
    assert!(
        record["detail"]
            .as_str()
            .unwrap()
            .contains("logging.log_level")
    );
}

#[test]
fn auth_event_record_maps_kind_and_outcome() {
    let record = auth_event_record(
        "login_denied",
        Some("sub-1"),
        Some("bob@example.com"),
        Some("10.0.0.2"),
        Some("Mozilla/5.0"),
        Some("no role rule matched"),
    );
    assert_eq!(record["event"], "auth.login_denied");
    assert_eq!(record["outcome"], "denied");
    assert_eq!(record["sub"], "sub-1");
    assert_eq!(record["email"], "bob@example.com");
    assert_eq!(record["detail"], "no role rule matched");

    let created = auth_event_record("token_created", None, None, None, None, Some("x"));
    assert_eq!(created["event"], "auth.token_created");
    assert_eq!(created["outcome"], "success");

    let failed = auth_event_record(
        "login_failure",
        None,
        None,
        Some("10.0.0.3"),
        None,
        Some("invalid-state"),
    );
    assert_eq!(failed["event"], "auth.login_failure");
    assert_eq!(failed["outcome"], "failure");
    assert_eq!(failed["ip"], "10.0.0.3");
}

#[test]
fn system_event_is_structured_and_keeps_legacy_line() {
    let event = SystemEvent::ProcessFatal {
        program_id: Uuid::new_v4(),
        program_name: "demo".into(),
        pid: Some(42),
        uptime_secs: 1,
        exit_code: Some(1),
        signal: None,
        msg: "boom".into(),
        log_tail: None,
    };
    let (record, legacy) = system_record(&event);
    assert_eq!(record["event"], "system.process_fatal");
    assert_eq!(record["outcome"], "error");
    assert_eq!(record["program"], "demo");
    assert!(record["detail"].as_str().unwrap().contains("boom"));
    assert!(legacy.contains("[SYSTEM]"));
    assert!(legacy.contains("FATAL"));
}

#[test]
fn writer_dual_writes_and_flushes() {
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
    let (record, legacy) = http_record_for("/api/v1/stack");
    log.log(record, legacy);
    log.flush();

    let records = read_records(dir.path(), "audit.jsonl");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["event"], "http.request");
    assert_eq!(records[0]["request_id"], "req-1");
    assert_eq!(records[0]["seq"], 1);
    assert_eq!(records[0]["prev_hash"], genesis_hash());
    assert!(records[0]["hash"].as_str().unwrap().len() == 64);
    assert!(records[0].get("hmac").is_none());

    let legacy = std::fs::read_to_string(dir.path().join("audit.log")).unwrap();
    assert!(legacy.contains("Action=POST"));
    assert!(legacy.contains("Path=/api/v1/stack"));
}

#[test]
fn chain_links_records_and_hmac_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let key = b"audit-hmac-key".to_vec();
    let log = AuditLog::new(AuditConfig {
        hmac_key: Some(key.clone()),
        ..AuditConfig::for_dir(dir.path().to_path_buf())
    });
    for i in 0..3 {
        let (record, legacy) = http_record_for(&format!("/api/v1/stack/{i}"));
        log.log(record, legacy);
    }
    log.flush();

    let records = read_records(dir.path(), "audit.jsonl");
    assert_eq!(records.len(), 3);
    let mut prev = genesis_hash();
    for (i, record) in records.iter().enumerate() {
        assert_eq!(record["seq"], (i + 1) as u64);
        assert_eq!(record["prev_hash"], prev);
        let mut stripped = record.clone();
        stripped.as_object_mut().unwrap().remove("hash");
        stripped.as_object_mut().unwrap().remove("hmac");
        let expected = compute_hash(&prev, &stripped);
        assert_eq!(record["hash"], expected);
        let expected_hmac = compute_hmac(&key, &expected);
        assert_eq!(record["hmac"], expected_hmac);
        prev = expected;
    }
}

#[test]
fn rotation_splits_files_and_chain_continues() {
    let dir = tempfile::tempdir().unwrap();
    let log = AuditLog::new(AuditConfig {
        max_file_bytes: 300,
        ..AuditConfig::for_dir(dir.path().to_path_buf())
    });
    for i in 0..6 {
        let (record, legacy) = http_record_for(&format!("/api/v1/stack/{i}"));
        log.log(record, legacy);
    }
    log.flush();

    let rotated: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("audit.jsonl."))
        .collect();
    assert!(!rotated.is_empty(), "size threshold must rotate the file");

    // Active file continues the sequence from the rotated segment.
    let active = read_records(dir.path(), "audit.jsonl");
    assert!(!active.is_empty());
    let first = &active[0];
    assert!(first["seq"].as_u64().unwrap() > 1);
    assert_ne!(first["prev_hash"], genesis_hash());
}

#[test]
fn resume_continues_chain_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let last_hash;
    {
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        for i in 0..2 {
            let (record, legacy) = http_record_for(&format!("/api/v1/stack/{i}"));
            log.log(record, legacy);
        }
        log.flush();
        let records = read_records(dir.path(), "audit.jsonl");
        last_hash = records[1]["hash"].as_str().unwrap().to_string();
    }

    let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
    let (record, legacy) = http_record_for("/api/v1/stack/resumed");
    log.log(record, legacy);
    log.flush();

    let records = read_records(dir.path(), "audit.jsonl");
    assert_eq!(records.len(), 3);
    assert_eq!(records[2]["seq"], 3);
    assert_eq!(records[2]["prev_hash"], last_hash);
}

#[test]
fn pre_chain_tail_starts_a_fresh_segment() {
    let dir = tempfile::tempdir().unwrap();
    // A schema-1 record without chain fields (written before P2).
    std::fs::write(
        dir.path().join("audit.jsonl"),
        "{\"event\":\"http.request\",\"schema\":1}\n",
    )
    .unwrap();
    let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
    let (record, legacy) = http_record_for("/api/v1/stack");
    log.log(record, legacy);
    log.flush();

    let records = read_records(dir.path(), "audit.jsonl");
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["seq"], 1);
    assert_eq!(records[1]["prev_hash"], genesis_hash());
}

#[test]
fn rotated_files_are_owner_only() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(AuditConfig::for_dir(dir.path().to_path_buf()));
        let (record, legacy) = http_record_for("/api/v1/stack");
        log.log(record, legacy);
        log.flush();
        let mode = std::fs::metadata(dir.path().join("audit.jsonl"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}
