use chrono::{Local, Utc};
use common::WsMessage;
use common::config::{LogDriver, LogTimestamp};
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::process::{ChildStderr, ChildStdout};
use tokio::sync::broadcast;
use uuid::Uuid;

// /// Production max line length (16KB)
// /// Prevents unbounded single-line output from causing OOM or WS disconnect
// const MAX_LINE_LENGTH: usize = 16 * 1024;

#[derive(Debug, Clone, Copy)]
pub enum LogSource {
    Stdout,
    Stderr,
}

impl LogSource {
    fn extension(&self) -> &'static str {
        match self {
            Self::Stdout => "out",
            Self::Stderr => "err",
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

#[derive(Clone)]
pub struct LogConfig {
    pub log_dir: PathBuf,
    pub max_size: u64, // bytes
    pub backups: u32,
    pub driver: LogDriver,
    pub program_name: String,
    pub max_line_bytes: usize,
    /// Timestamp prefix mode for captured child log lines.
    pub timestamp: LogTimestamp,
    /// Supervisor-style custom log path; when set, overrides `{log_dir}/{uuid}.{out|err}`.
    pub custom_path: Option<PathBuf>,
}

/// Resolve on-disk log path for a program (custom path or default UUID file).
/// Custom paths must canonicalize under `log_dir`.
pub fn resolve_log_file_path(
    log_dir: &Path,
    id: Uuid,
    source: LogSource,
    stdout_logfile: Option<&str>,
    stderr_logfile: Option<&str>,
) -> anyhow::Result<PathBuf> {
    let custom = match source {
        LogSource::Stdout => stdout_logfile,
        LogSource::Stderr => stderr_logfile,
    };
    match custom.filter(|s| !s.trim().is_empty()) {
        None => Ok(log_dir.join(format!("{}.{}", id, source.extension()))),
        Some(path) => common::resolve_confined_log_path(log_dir, path),
    }
}

/// Resolve on-disk log path for a program (custom path or default UUID file).
pub fn log_file_path(
    log_dir: &Path,
    id: Uuid,
    source: LogSource,
    stdout_logfile: Option<&str>,
    stderr_logfile: Option<&str>,
) -> PathBuf {
    resolve_log_file_path(log_dir, id, source, stdout_logfile, stderr_logfile)
        .unwrap_or_else(|_| log_dir.join(format!("{}.{}", id, source.extension())))
}

/// Read pipe stream, write to file, and broadcast over WebSocket.
#[allow(unused_assignments)]
pub fn spawn_log_consumer(
    id: Uuid,
    source: LogSource,
    mut stream: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    config: LogConfig,
    tx: broadcast::Sender<WsMessage>,
) {
    tokio::spawn(async move {
        // Fixed-size chunk reads; avoid unbounded BufReader::lines()
        let mut chunk = vec![0u8; 8192];
        let mut line_buf = Vec::new();

        // Storage setup
        let mut file_opt = None;
        #[allow(unused_assignments)]
        let mut current_size = 0;
        // Effective driver for this consumer. When the log file cannot be set
        // up, the consumer falls back to the Stdout driver instead of exiting:
        // it is the sole reader of the child's pipe, so returning would close
        // the read end and the child would die on EPIPE (or block forever on a
        // full pipe) with every subsequent output line lost.
        let mut driver = config.driver;

        let file_path = config.custom_path.clone().unwrap_or_else(|| {
            config
                .log_dir
                .join(format!("{}.{}", id, source.extension()))
        });

        let rotate_dir = file_path.parent().unwrap_or(&config.log_dir).to_path_buf();
        let rotate_name = file_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("{}.{}", id, source.extension()));

        if driver == LogDriver::File {
            if let Some(parent) = file_path.parent() {
                if let Err(e) = fs::create_dir_all(parent).await {
                    tracing::error!(
                        "Failed to create log dir {:?}: {} — falling back to the Stdout driver for '{}' so the child's output keeps flowing",
                        parent,
                        e,
                        config.program_name
                    );
                    driver = LogDriver::Stdout;
                }
            } else if let Err(e) = fs::create_dir_all(&config.log_dir).await {
                tracing::error!(
                    "Failed to create log dir {:?}: {} — falling back to the Stdout driver for '{}'",
                    config.log_dir,
                    e,
                    config.program_name
                );
                driver = LogDriver::Stdout;
            }
            if driver == LogDriver::File {
                match OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&file_path)
                    .await
                {
                    Ok(f) => {
                        current_size = fs::metadata(&file_path).await.map(|m| m.len()).unwrap_or(0);
                        file_opt = Some(f);
                    }
                    Err(e) => {
                        tracing::error!(
                            "Failed to open log file {:?}: {} — falling back to the Stdout driver for '{}'",
                            file_path,
                            e,
                            config.program_name
                        );
                        driver = LogDriver::Stdout;
                    }
                }
            }
        }

        let mut stdout_handle = tokio::io::stdout();
        let prefix = format!("[{}:{}] ", config.program_name, source.as_str());

        // Batched output state: lines accumulate into `write_buf` and go out
        // in one write per chunk. A per-line tokio write crosses into the
        // blocking pool every call and throttles flood drains to ~6k lines/s
        // (measured in the RES-2 benchmark); one batched write restores it.
        let mut write_buf = String::new();

        // Internal macro: unified line output (shared logic). Appends to the
        // batch buffer and broadcasts; the actual write happens once per chunk.
        // The line arrives as a borrowed &str so the common valid-UTF-8 path
        // never allocates; pieces are pushed as bytes instead of going through
        // format!'s per-line machinery.
        macro_rules! emit_line {
            ($line_str:expr, $chunk_ts:expr) => {{
                let line_str: &str = $line_str;
                // Timestamp prefix, captured at consume time. `None` keeps raw
                // lines. The rendered stamp has second precision anyway, so
                // the clock is read once per chunk and shared by its lines.
                match &$chunk_ts {
                    Some(ts) => {
                        write_buf.push('[');
                        write_buf.push_str(ts);
                        write_buf.push_str("] ");
                        write_buf.push_str(&prefix);
                        write_buf.push_str(line_str);
                        write_buf.push('\n');
                    }
                    None => {
                        write_buf.push_str(&prefix);
                        write_buf.push_str(line_str);
                        write_buf.push('\n');
                    }
                }

                // Lazy WebSocket broadcast
                if tx.receiver_count() > 0 {
                    let msg = WsMessage::Log {
                        id,
                        source: source.as_str().to_string(),
                        line: line_str.to_string(),
                    };
                    let _ = tx.send(msg);
                }
            }};
        }

        // Core bounded read loop
        loop {
            // One clock read per chunk: the rendered timestamp carries second
            // precision only, so every line in this chunk shares one stamp.
            let chunk_ts = match config.timestamp {
                LogTimestamp::None => None,
                LogTimestamp::Utc => Some(Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                LogTimestamp::Local => Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
            };

            // Fixed-length reads; never unbounded memory growth
            let n = match stream.read(&mut chunk).await {
                Ok(n) if n > 0 => n,
                _ => {
                    // EOF or disconnect: flush remaining partial line
                    if !line_buf.is_empty() {
                        // Zero-copy when the tail is valid UTF-8; the lossy
                        // fallback keeps the on-disk bytes identical to what
                        // the per-line implementation wrote.
                        let final_line = match std::str::from_utf8(&line_buf) {
                            Ok(s) => s,
                            Err(_) => &String::from_utf8_lossy(&line_buf),
                        };
                        emit_line!(final_line, chunk_ts);
                    }
                    break;
                }
            };

            let mut start = 0;
            for i in 0..n {
                if chunk[i] == b'\n' {
                    line_buf.extend_from_slice(&chunk[start..i]);
                    // Strip trailing \r (CRLF compatibility)
                    if line_buf.last() == Some(&b'\r') {
                        line_buf.pop();
                    }

                    let final_line = match std::str::from_utf8(&line_buf) {
                        Ok(s) => s,
                        Err(_) => &String::from_utf8_lossy(&line_buf),
                    };
                    emit_line!(final_line, chunk_ts);

                    line_buf.clear();
                    start = i + 1;
                } else if line_buf.len() + (i - start) >= config.max_line_bytes {
                    // OOM guard: at max length, flush without waiting for newline
                    line_buf.extend_from_slice(&chunk[start..=i]);
                    let mut final_line = String::from_utf8_lossy(&line_buf).into_owned();
                    final_line.push_str("...[TRUNCATED]");

                    emit_line!(final_line.as_str(), chunk_ts);

                    line_buf.clear();
                    start = i + 1;
                }
            }

            // One batched write per chunk. The buffer is bounded by a single
            // 8 KiB read's worth of lines; the rotation check moves here and
            // runs against the batch size.
            if !write_buf.is_empty() {
                if driver == LogDriver::Stdout {
                    let _ = stdout_handle.write_all(write_buf.as_bytes()).await;
                } else if let Some(file) = &mut file_opt {
                    if current_size + write_buf.len() as u64 > config.max_size {
                        let _ = file.flush().await;
                        if config.backups == 0 {
                            // Supervisord `backups=0` semantics: keep no old
                            // copies — the active file is truncated at
                            // rotation. Skipping rotation entirely (the old
                            // behavior) reset the size counter while the file
                            // kept growing without bound.
                            match file.set_len(0).await {
                                Ok(()) => current_size = 0,
                                Err(e) => {
                                    tracing::error!(
                                        "Log truncation failed for {}: {}",
                                        rotate_name,
                                        e
                                    );
                                }
                            }
                        } else if let Err(e) =
                            rotate_logs(&rotate_dir, &rotate_name, config.backups).await
                        {
                            tracing::error!("Log rotation failed for {}: {}", rotate_name, e);
                        } else {
                            current_size = 0;
                        }

                        match OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(&file_path)
                            .await
                        {
                            Ok(f) => {
                                *file = f;
                            }
                            Err(e) => {
                                tracing::error!(
                                    "Failed to reopen log file {:?} after rotation: {}",
                                    file_path,
                                    e
                                );
                            }
                        }
                    }

                    if let Err(e) = file.write_all(write_buf.as_bytes()).await {
                        tracing::error!("Failed to write log for {}: {}", id, e);
                    } else {
                        current_size += write_buf.len() as u64;
                    }
                }
                write_buf.clear();
            }

            // Buffer incomplete line tail for next iteration
            if start < n {
                line_buf.extend_from_slice(&chunk[start..n]);
            }
        }

        // Final flush: drain the batch buffer (EOF tail line), then the file
        if !write_buf.is_empty() {
            if driver == LogDriver::Stdout {
                let _ = stdout_handle.write_all(write_buf.as_bytes()).await;
            } else if let Some(file) = &mut file_opt {
                let _ = file.write_all(write_buf.as_bytes()).await;
            }
        }
        if let Some(mut f) = file_opt {
            let _ = f.flush().await;
        }
    });
}

/// Rotate log files.
/// file.out -> file.out.1
/// file.out.1 -> file.out.2
async fn rotate_logs(dir: &Path, filename: &str, backups: u32) -> std::io::Result<()> {
    // Shift from last backup: .N -> .(N+1)
    // e.g. backups = 3: delete .3, .2 -> .3, .1 -> .2, .0 -> .1 (active -> .1)

    for i in (0..backups).rev() {
        let src_ext = if i == 0 {
            "".to_string()
        } else {
            format!(".{}", i)
        };
        let dst_ext = format!(".{}", i + 1);

        let src = dir.join(format!("{}{}", filename, src_ext));
        let dst = dir.join(format!("{}{}", filename, dst_ext));

        if src.exists() {
            // Remove destination if it exists (e.g. .3)
            if dst.exists() {
                let _ = fs::remove_file(&dst).await;
            }
            // Rename into place
            fs::rename(&src, &dst).await?;
        }
    }
    Ok(())
}

pub fn capture_stdout(
    id: Uuid,
    stream: ChildStdout,
    config: LogConfig,
    tx: broadcast::Sender<WsMessage>,
) {
    spawn_log_consumer(id, LogSource::Stdout, stream, config, tx);
}

pub fn capture_stderr(
    id: Uuid,
    stream: ChildStderr,
    config: LogConfig,
    tx: broadcast::Sender<WsMessage>,
) {
    spawn_log_consumer(id, LogSource::Stderr, stream, config, tx);
}

/// Append a superd-attributed diagnostic line to the program stderr log and broadcast over WS.
pub async fn emit_superd_line(
    id: Uuid,
    line: &str,
    log_dir: &Path,
    stdout_logfile: Option<&str>,
    stderr_logfile: Option<&str>,
    timestamp: LogTimestamp,
    tx: &broadcast::Sender<WsMessage>,
) {
    let ts = match timestamp {
        LogTimestamp::Local => Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string()),
        LogTimestamp::Utc => Some(Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        LogTimestamp::None => None,
    };
    let prefixed = match ts {
        Some(ts) => format!("[{ts}] [superd] {line}"),
        None => format!("[superd] {line}"),
    };
    let path = match resolve_log_file_path(
        log_dir,
        id,
        LogSource::Stderr,
        stdout_logfile,
        stderr_logfile,
    ) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("Refusing to write stderr log for {}: {}", id, e);
            return;
        }
    };

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent).await;
    }
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await
    {
        let _ = file.write_all(format!("{prefixed}\n").as_bytes()).await;
        let _ = file.flush().await;
    }

    let _ = tx.send(WsMessage::Log {
        id,
        source: "superd".to_string(),
        line: prefixed,
    });
}

/// Read last N lines from a log file (historical log API).
///
/// Scans backwards in 64 KiB chunks instead of slurping the whole file:
/// default rotation caps files at a few MB, but a custom
/// `[child_logging] max_size_mb` can reach gigabytes and this runs on the
/// request path. The backwards scan is bounded (`MAX_TAIL_SCAN_BYTES`) — if
/// the requested lines do not exist within that budget, the last lines of the
/// budgeted tail are returned.
pub async fn read_log_lines(
    log_dir: &Path,
    id: Uuid,
    source: LogSource,
    max_lines: u32,
    stdout_logfile: Option<&str>,
    stderr_logfile: Option<&str>,
) -> Option<String> {
    let path = resolve_log_file_path(log_dir, id, source, stdout_logfile, stderr_logfile).ok()?;
    if !path.exists() {
        return None;
    }

    const CHUNK: u64 = 64 * 1024;
    const MAX_TAIL_SCAN_BYTES: u64 = 8 * 1024 * 1024;

    let mut file = tokio::fs::File::open(&path).await.ok()?;
    let len = file.metadata().await.ok()?.len();
    if len == 0 {
        return None;
    }

    // Scan backwards until the region holds more than `max_lines` newlines,
    // the start of the file is reached, or the scan budget is exhausted.
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut pos = len;
    let mut newlines = 0usize;
    let mut scanned = 0u64;
    while pos > 0 && newlines <= max_lines as usize && scanned < MAX_TAIL_SCAN_BYTES {
        let take = CHUNK.min(pos) as usize;
        pos -= take as u64;
        file.seek(SeekFrom::Start(pos)).await.ok()?;
        let mut buf = vec![0u8; take];
        file.read_exact(&mut buf).await.ok()?;
        newlines += buf.iter().filter(|&&b| b == b'\n').count();
        scanned += take as u64;
        chunks.insert(0, buf);
    }

    // Stopping early (pos > 0) means the first chunk may begin mid-line:
    // drop the partial head line before selecting the tail.
    let stopped_early = pos > 0;
    let data: Vec<u8> = chunks.concat();
    let text = String::from_utf8_lossy(&data);
    let mut lines: Vec<&str> = text.lines().collect();
    if stopped_early && !lines.is_empty() {
        lines.remove(0);
    }
    if lines.is_empty() {
        return None;
    }
    let start = lines.len().saturating_sub(max_lines as usize);
    Some(lines[start..].join("\n"))
}

/// Read last N bytes of log file (alert snapshot; File driver only).
pub async fn read_log_tail(
    log_dir: &Path,
    id: Uuid,
    source: LogSource,
    max_bytes: u64,
    stdout_logfile: Option<&str>,
    stderr_logfile: Option<&str>,
) -> Option<String> {
    let path = resolve_log_file_path(log_dir, id, source, stdout_logfile, stderr_logfile).ok()?;

    if !path.exists() {
        return None;
    }

    // Sync IO for a small tail read is acceptable here; keeps the runtime simple.
    match tokio::fs::File::open(&path).await {
        Ok(mut file) => {
            let len = file.metadata().await.ok()?.len();
            if len == 0 {
                return None;
            }

            // let start = if len > max_bytes { len - max_bytes } else { 0 };
            let start = len.saturating_sub(max_bytes);

            if file.seek(SeekFrom::Start(start)).await.is_err() {
                return None;
            }

            let mut buffer = vec![0; max_bytes as usize];
            let n = file.read(&mut buffer).await.ok()?;

            // Decode UTF-8, lossy on invalid bytes
            let s = String::from_utf8_lossy(&buffer[..n]).to_string();
            Some(s)
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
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
}
