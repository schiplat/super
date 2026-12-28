use super_core::logger::{self, LogSource};
use uuid::Uuid;

#[tokio::test]
async fn test_read_log_lines_tail() {
    let dir = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let path = dir.path().join(format!("{}.out", id));
    let content = (1..=20)
        .map(|i| format!("line-{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    tokio::fs::write(&path, format!("{content}\n"))
        .await
        .unwrap();

    let tail = logger::read_log_lines(dir.path(), id, LogSource::Stdout, 5, None, None)
        .await
        .unwrap();
    let lines: Vec<&str> = tail.lines().collect();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0], "line-16");
    assert_eq!(lines[4], "line-20");
}

#[tokio::test]
async fn test_read_log_lines_custom_path() {
    let dir = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let custom = dir.path().join("myapp.stdout.log");
    tokio::fs::write(&custom, "custom-log-line\n")
        .await
        .unwrap();

    let tail = logger::read_log_lines(
        dir.path(),
        id,
        LogSource::Stdout,
        10,
        Some(custom.to_str().unwrap()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(tail.trim(), "custom-log-line");
}

#[tokio::test]
async fn test_read_log_lines_rejects_path_outside_log_dir() {
    let dir = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let outside = std::env::temp_dir().join(format!("super-outside-{}.log", id));
    tokio::fs::write(&outside, "secret\n").await.unwrap();

    let tail = logger::read_log_lines(
        dir.path(),
        id,
        LogSource::Stdout,
        10,
        Some(outside.to_str().unwrap()),
        None,
    )
    .await;
    assert!(tail.is_none());
    let _ = tokio::fs::remove_file(outside).await;
}

/// The backwards tail scan must match a full-file read even when the file
/// spans multiple 64 KiB chunks, and must not touch lines it does not need.
/// (The old implementation slurped the whole file into memory per request.)
#[tokio::test]
async fn test_read_log_lines_multi_chunk_file() {
    let dir = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4();
    let path = dir.path().join(format!("{}.out", id));

    // 30000 short lines (~200 KB) spans several 64 KiB chunks.
    let total = 30000usize;
    let mut body = String::with_capacity(total * 8);
    for i in 0..total {
        body.push_str(&format!("line-{i}\n"));
    }
    tokio::fs::write(&path, &body).await.unwrap();

    let tail = logger::read_log_lines(dir.path(), id, LogSource::Stdout, 10, None, None)
        .await
        .unwrap();
    let expected: Vec<String> = ((total - 10)..total).map(|i| format!("line-{i}")).collect();
    assert_eq!(tail, expected.join("\n"));

    // Whole-file request still returns everything.
    let all = logger::read_log_lines(dir.path(), id, LogSource::Stdout, 50000, None, None)
        .await
        .unwrap();
    assert_eq!(all.lines().count(), total);
    assert!(all.starts_with("line-0"));
}

// ---- Byte-identity harness for the batched log consumer ----
//
// The consumer was rewritten to batch writes and avoid per-line allocations.
// This reference implements the ORIGINAL per-line semantics (lossy UTF-8 per
// line, CRLF strip, OOM guard + "...[TRUNCATED]", EOF tail) so the new
// implementation can be checked byte-for-byte against it.

fn reference_render(input: &[u8], prefix: &str, max_line_bytes: usize) -> String {
    let mut out = String::new();
    let mut line_buf: Vec<u8> = Vec::new();
    let mut start = 0usize;
    fn emit(out: &mut String, prefix: &str, line: &[u8]) {
        let s = String::from_utf8_lossy(line);
        out.push_str(prefix);
        out.push_str(&s);
        out.push('\n');
    }
    let mut i = 0usize;
    while i < input.len() {
        if input[i] == b'\n' {
            line_buf.extend_from_slice(&input[start..i]);
            if line_buf.last() == Some(&b'\r') {
                line_buf.pop();
            }
            emit(&mut out, prefix, &line_buf);
            line_buf.clear();
            start = i + 1;
        } else if line_buf.len() + (i - start) >= max_line_bytes {
            line_buf.extend_from_slice(&input[start..=i]);
            let mut owned = String::from_utf8_lossy(&line_buf).into_owned();
            owned.push_str("...[TRUNCATED]");
            emit(&mut out, prefix, owned.as_bytes());
            line_buf.clear();
            start = i + 1;
        }
        i += 1;
    }
    if start < input.len() {
        line_buf.extend_from_slice(&input[start..]);
    }
    if !line_buf.is_empty() {
        emit(&mut out, prefix, &line_buf);
    }
    out
}

#[tokio::test]
async fn consumer_output_matches_reference_byte_for_byte() {
    use common::config::{LogDriver, LogTimestamp};
    use super_core::logger::LogConfig;
    use uuid::Uuid as U;

    let dir = tempfile::tempdir().unwrap();
    let id = U::new_v4();
    let (tx, _rx) = tokio::sync::broadcast::channel(16);
    let config = LogConfig {
        log_dir: dir.path().to_path_buf(),
        max_size: 1024 * 1024,
        backups: 1,
        driver: LogDriver::File,
        program_name: "bench".into(),
        max_line_bytes: 64,
        timestamp: LogTimestamp::None, // deterministic: no clock in output
        custom_path: None,
    };

    // Exercises: plain lines, multi-byte UTF-8, CRLF, empty line, invalid
    // UTF-8 bytes (lossy), an OOM-guard truncation, a long line split across
    // the guard, and an EOF tail without a trailing newline.
    let mut input: Vec<u8> = Vec::new();
    input.extend_from_slice(b"hello world\n");
    input.extend_from_slice("multi 中文 line\n".as_bytes());
    input.extend_from_slice(b"crlf\r\n");
    input.extend_from_slice(b"\n");
    input.extend_from_slice(b"bad \xff\xfe bytes\n");
    input.extend_from_slice(&[b'x'; 100]);
    input.extend_from_slice(b"\n");
    input.extend_from_slice(b"tail-no-newline");

    logger::spawn_log_consumer(
        id,
        LogSource::Stdout,
        std::io::Cursor::new(input.clone()),
        config,
        tx,
    );

    let prefix = "[bench:stdout] ";
    let expected = reference_render(&input, prefix, 64);
    let path = dir.path().join(format!("{id}.out"));

    // The consumer runs on a detached task; poll until it drains the stream.
    let mut got = String::new();
    for _ in 0..100 {
        if let Ok(bytes) = tokio::fs::read(&path).await {
            got = String::from_utf8_lossy(&bytes).into_owned();
            if got.as_bytes() == expected.as_bytes() {
                return; // byte-for-byte match
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!(
        "consumer output differs from reference\n--- expected ---\n{expected:?}\n--- got ---\n{got:?}"
    );
}
