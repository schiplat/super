//! Audit JSONL hash chain: canonicalization, sealing, and offline verification.
//!
//! Shared by the daemon (writer + query API) and the CLI (`super audit
//! verify`) so both compute and verify the chain with the exact same rules.
//!
//! Chain rule:
//! - `hash = SHA-256(prev_hash + "\n" + canonical_json(record without hash/hmac))`
//! - `prev_hash` is the previous record's `hash` (genesis = 64 zeros)
//! - optional `hmac = HMAC-SHA256(key, hash)` (keyed tamper evidence)

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// Version of the JSONL record shape.
pub const SCHEMA_VERSION: u32 = 1;

type HmacSha256 = Hmac<Sha256>;

/// `prev_hash` of the first record in a chain segment.
pub fn genesis_hash() -> String {
    "0".repeat(64)
}

/// Deterministic JSON serialization (object keys sorted) used for hashing.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// `SHA-256(prev_hash + "\n" + canonical_json(record without hash/hmac))`.
pub fn compute_hash(prev_hash: &str, record: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prev_hash.as_bytes());
    hasher.update(b"\n");
    hasher.update(canonical_json(record).as_bytes());
    hex::encode(hasher.finalize())
}

/// `HMAC-SHA256(key, hash)` as lowercase hex.
pub fn compute_hmac(key: &[u8], hash: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 accepts keys of any length");
    mac.update(hash.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Add `seq`, `prev_hash`, `hash` (and `hmac` when keyed) to a record.
/// Returns the serialized line and its `hash` (the next record's `prev_hash`).
pub fn seal_record(
    seq: u64,
    prev_hash: &str,
    hmac_key: Option<&[u8]>,
    record: Value,
) -> (String, String) {
    let mut obj = match record {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    obj.remove("hash");
    obj.remove("hmac");
    obj.insert("seq".into(), json!(seq));
    obj.insert("prev_hash".into(), json!(prev_hash));
    let body = Value::Object(obj.clone());
    let hash = compute_hash(prev_hash, &body);
    obj.insert("hash".into(), json!(hash));
    if let Some(key) = hmac_key {
        let tag = compute_hmac(key, &hash);
        obj.insert("hmac".into(), json!(tag));
    }
    (Value::Object(obj).to_string(), hash)
}

/// `audit.jsonl` files in verification order: rotated segments oldest first,
/// then the active `audit.jsonl` last.
pub fn list_jsonl_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut rotated = Vec::new();
    let mut active = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "audit.jsonl" {
            active = Some(entry.path());
        } else if name.starts_with("audit.jsonl.") {
            rotated.push(entry.path());
        }
    }
    rotated.sort();
    if let Some(active) = active {
        rotated.push(active);
    }
    rotated
}

/// One integrity problem found during verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditVerifyError {
    pub file: String,
    /// 1-based line number within the file (`0` for file-level problems).
    pub line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub reason: String,
}

/// Result of verifying an audit directory.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AuditVerifyReport {
    pub ok: bool,
    pub dir: String,
    /// Number of `audit.jsonl*` files inspected.
    pub files: usize,
    /// Total records (chained + legacy prefix).
    pub records: usize,
    /// Records carrying `seq` / `prev_hash` / `hash`.
    pub chained_records: usize,
    /// Pre-chain (schema-1) records skipped before the chain started.
    pub skipped_legacy: usize,
    pub head_seq: Option<u64>,
    pub head_hash: Option<String>,
    /// True when an HMAC key was supplied and every record's `hmac` was checked.
    pub hmac_checked: bool,
    pub errors: Vec<AuditVerifyError>,
}

/// Verify every `audit.jsonl*` file in `dir`.
///
/// The first chained record anchors the segment (its `prev_hash` may be
/// genesis or, when older rotated files were pruned, an unknown hash). From
/// there every record must link to its predecessor, keep consecutive `seq`
/// values, match its recomputed `hash`, and — when `hmac_key` is given —
/// carry a matching `hmac`.
pub fn verify_dir(dir: &Path, hmac_key: Option<&[u8]>) -> AuditVerifyReport {
    let mut report = AuditVerifyReport {
        dir: dir.display().to_string(),
        hmac_checked: hmac_key.is_some(),
        ..Default::default()
    };
    let files = list_jsonl_files(dir);
    if files.is_empty() {
        report.errors.push(AuditVerifyError {
            file: String::new(),
            line: 0,
            seq: None,
            reason: format!("no audit.jsonl files found in {}", dir.display()),
        });
        return report;
    }
    report.files = files.len();

    let mut chain_started = false;
    let mut expected_prev = genesis_hash();
    let mut expected_seq: u64 = 0;

    for path in &files {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) => {
                report.errors.push(AuditVerifyError {
                    file: file_name,
                    line: 0,
                    seq: None,
                    reason: format!("cannot read file: {e}"),
                });
                continue;
            }
        };
        for (idx, line) in BufReader::new(file).lines().enumerate() {
            let line_no = idx + 1;
            let Ok(line) = line else {
                report.errors.push(AuditVerifyError {
                    file: file_name.clone(),
                    line: line_no,
                    seq: None,
                    reason: "cannot read line".into(),
                });
                continue;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let record: Value = match serde_json::from_str(trimmed) {
                Ok(record) => record,
                Err(e) => {
                    report.errors.push(AuditVerifyError {
                        file: file_name.clone(),
                        line: line_no,
                        seq: None,
                        reason: format!("invalid JSON: {e}"),
                    });
                    continue;
                }
            };
            report.records += 1;

            let seq = record.get("seq").and_then(Value::as_u64);
            let hash = record.get("hash").and_then(Value::as_str);
            let prev = record.get("prev_hash").and_then(Value::as_str);
            let (Some(seq), Some(hash), Some(prev)) = (seq, hash, prev) else {
                if chain_started {
                    report.errors.push(AuditVerifyError {
                        file: file_name.clone(),
                        line: line_no,
                        seq: None,
                        reason: "unchained record after chain start".into(),
                    });
                } else {
                    report.skipped_legacy += 1;
                }
                continue;
            };

            report.chained_records += 1;
            if chain_started {
                if prev != expected_prev {
                    report.errors.push(AuditVerifyError {
                        file: file_name.clone(),
                        line: line_no,
                        seq: Some(seq),
                        reason: format!(
                            "prev_hash mismatch (expected {expected_prev}, got {prev})"
                        ),
                    });
                }
                if seq != expected_seq {
                    report.errors.push(AuditVerifyError {
                        file: file_name.clone(),
                        line: line_no,
                        seq: Some(seq),
                        reason: format!("seq mismatch (expected {expected_seq}, got {seq})"),
                    });
                }
            } else {
                chain_started = true;
            }

            let mut stripped = record.clone();
            if let Some(obj) = stripped.as_object_mut() {
                obj.remove("hash");
                obj.remove("hmac");
            }
            let computed = compute_hash(prev, &stripped);
            if computed != hash {
                report.errors.push(AuditVerifyError {
                    file: file_name.clone(),
                    line: line_no,
                    seq: Some(seq),
                    reason: format!("hash mismatch (expected {computed}, got {hash})"),
                });
            }
            if let Some(key) = hmac_key {
                match record.get("hmac").and_then(Value::as_str) {
                    Some(tag) if tag == compute_hmac(key, hash) => {}
                    Some(_) => report.errors.push(AuditVerifyError {
                        file: file_name.clone(),
                        line: line_no,
                        seq: Some(seq),
                        reason: "hmac mismatch".into(),
                    }),
                    None => report.errors.push(AuditVerifyError {
                        file: file_name.clone(),
                        line: line_no,
                        seq: Some(seq),
                        reason: "missing hmac".into(),
                    }),
                }
            }

            expected_prev = hash.to_string();
            expected_seq = seq.saturating_add(1);
            report.head_seq = Some(seq);
            report.head_hash = Some(hash.to_string());
        }
    }

    if report.chained_records == 0 && report.errors.is_empty() {
        report.errors.push(AuditVerifyError {
            file: String::new(),
            line: 0,
            seq: None,
            reason: "no chained records found".into(),
        });
    }
    report.ok = report.errors.is_empty() && report.chained_records > 0;
    report
}

#[cfg(test)]
mod tests {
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
}
