use common::{ProcessStatus, ProgramInfo, ProgramSummary, WsMessage};
use futures_util::StreamExt;
use http_body_util::Full as FullBody;
use hyper::Request as HyperRequest;
use reqwest::header;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_tungstenite::connect_async;
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub enum WaitTarget {
    Up,      // Running/Healthy
    Healthy, // Healthy only (readiness check passed)
    Down,    // Stopped

    // Restart-only: carries the previous PID
    // None if stopped before restart; Some holds the previous PID
    Restarted(Option<u32>),
}

/// Split a server string into (http_base_url, optional Unix socket path).
///
/// `unix:///run/superd.sock` → `("http://localhost", Some("/run/superd.sock"))`.
/// A relative `unix://run/superd.sock` resolves under `SUPER_ROOT` (else cwd).
/// Any other value is treated as an http(s) URL, trimmed of trailing slashes.
pub fn split_server(server: &str) -> (String, Option<PathBuf>) {
    let server = server.trim();
    if let Some(rest) = server.strip_prefix("unix://") {
        let socket = PathBuf::from(rest);
        let resolved = if socket.is_absolute() {
            socket
        } else {
            std::env::var("SUPER_ROOT")
                .map(|root| PathBuf::from(root).join(&socket))
                .unwrap_or(socket)
        };
        ("http://localhost".to_string(), Some(resolved))
    } else {
        (server.trim_end_matches('/').to_string(), None)
    }
}

/// Best-effort discovery of the daemon's default Unix socket endpoint.
///
/// Mirrors how the daemon resolves a relative `[server] socket` value:
/// `$SUPER_ROOT/run/superd.sock` (else `<cwd>/run/superd.sock`). Returns
/// `Some` only when that path exists and is a real socket file — a plain
/// file or symlink is ignored so a swapped/hijacked path can't silently
/// redirect the CLI to a different transport.
#[cfg(unix)]
pub fn discover_default_socket() -> Option<PathBuf> {
    let root = std::env::var_os("SUPER_ROOT")
        .map(PathBuf::from)
        .unwrap_or_default();
    discover_socket_at(&root)
}

/// Resolve `$root/run/superd.sock` when it is a real socket inode.
#[cfg(unix)]
fn discover_socket_at(root: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let candidate = root.join("run/superd.sock");
    let meta = std::fs::symlink_metadata(&candidate).ok()?;
    meta.file_type().is_socket().then_some(candidate)
}

#[cfg(not(unix))]
pub fn discover_default_socket() -> Option<PathBuf> {
    None
}

/// HTTP client that talks to the API over TCP (`http://`) or a Unix domain
/// socket (`unix://`). All request paths are built against `http://localhost`
/// in unix mode; the socket path is carried here and the host is ignored.
#[derive(Clone)]
pub enum ApiClient {
    Http(reqwest::Client),
    Unix(Box<UnixHttpClient>),
}

#[derive(Clone)]
pub struct UnixHttpClient {
    client: hyper_util::client::legacy::Client<hyperlocal::UnixConnector, FullBody<bytes::Bytes>>,
    socket: PathBuf,
    token: Option<String>,
}

impl ApiClient {
    pub fn get(&self, url: impl AsRef<str>) -> ApiRequest<'_> {
        ApiRequest {
            client: self,
            method: reqwest::Method::GET,
            url: url.as_ref().to_string(),
            body: None,
        }
    }
    pub fn post(&self, url: impl AsRef<str>) -> ApiRequest<'_> {
        ApiRequest {
            client: self,
            method: reqwest::Method::POST,
            url: url.as_ref().to_string(),
            body: None,
        }
    }
    pub fn put(&self, url: impl AsRef<str>) -> ApiRequest<'_> {
        ApiRequest {
            client: self,
            method: reqwest::Method::PUT,
            url: url.as_ref().to_string(),
            body: None,
        }
    }
    pub fn delete(&self, url: impl AsRef<str>) -> ApiRequest<'_> {
        ApiRequest {
            client: self,
            method: reqwest::Method::DELETE,
            url: url.as_ref().to_string(),
            body: None,
        }
    }
}

/// Response envelope covering both transports. Handlers only touch `status()`,
/// `json()` and `text()`, so they stay transport-agnostic.
pub enum ApiResponse {
    Http(reqwest::Response),
    Unix {
        status: reqwest::StatusCode,
        body: bytes::Bytes,
    },
}

impl ApiResponse {
    pub fn status(&self) -> reqwest::StatusCode {
        match self {
            ApiResponse::Http(r) => r.status(),
            ApiResponse::Unix { status, .. } => *status,
        }
    }
    pub async fn json<T: serde::de::DeserializeOwned>(self) -> anyhow::Result<T> {
        match self {
            ApiResponse::Http(r) => Ok(r.json().await?),
            ApiResponse::Unix { body, .. } => Ok(serde_json::from_slice(&body)?),
        }
    }
    pub async fn text(self) -> anyhow::Result<String> {
        match self {
            ApiResponse::Http(r) => Ok(r.text().await?),
            ApiResponse::Unix { body, .. } => Ok(String::from_utf8_lossy(&body).into_owned()),
        }
    }
}

/// Request builder mirroring the `reqwest` chain shape (`get/post/put/delete`
/// then `.json(&body).send()`), producing an [`ApiResponse`] on either
/// transport so all handler code stays transport-agnostic.
pub struct ApiRequest<'a> {
    client: &'a ApiClient,
    method: reqwest::Method,
    url: String,
    body: Option<bytes::Bytes>,
}

impl<'a> ApiRequest<'a> {
    pub fn json(mut self, value: &impl serde::Serialize) -> Self {
        self.body = serde_json::to_vec(value).ok().map(bytes::Bytes::from);
        self
    }

    pub async fn send(self) -> anyhow::Result<ApiResponse> {
        match self.client {
            ApiClient::Http(c) => {
                let mut rb = c.request(self.method.clone(), &self.url);
                if let Some(body) = &self.body {
                    rb = rb
                        .body(body.clone())
                        .header(header::CONTENT_TYPE, "application/json");
                }
                Ok(ApiResponse::Http(rb.send().await?))
            }
            ApiClient::Unix(u) => u.send(self.method, self.url, self.body).await,
        }
    }
}

impl UnixHttpClient {
    async fn send(
        &self,
        method: reqwest::Method,
        url: String,
        body: Option<bytes::Bytes>,
    ) -> anyhow::Result<ApiResponse> {
        use http_body_util::BodyExt;

        let parsed: Url = url.parse()?;
        let path = parsed.path().to_string();
        let path_and_query = match parsed.query() {
            Some(q) => format!("{path}?{q}"),
            None => path,
        };
        let unix_uri = hyperlocal::Uri::new(&self.socket, &path_and_query);

        let mut builder = HyperRequest::builder()
            .method(method.as_str())
            .uri(unix_uri);
        if let Some(token) = &self.token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let req = match body {
            Some(b) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(FullBody::from(b))?,
            None => builder.body(FullBody::new(bytes::Bytes::new()))?,
        };
        let resp = self.client.request(req).await?;
        let (parts, resp_body) = resp.into_parts();
        let body = resp_body.collect().await?.to_bytes();
        Ok(ApiResponse::Unix {
            status: parts.status,
            body,
        })
    }
}

/// Build an HTTP client with optional Bearer token.
pub fn build_client(token: Option<&String>) -> anyhow::Result<reqwest::Client> {
    let mut headers = header::HeaderMap::new();
    if let Some(t) = token {
        let mut auth_val = header::HeaderValue::from_str(&format!("Bearer {t}"))?;
        auth_val.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, auth_val);
    }
    let client = reqwest::Client::builder()
        .default_headers(headers)
        // reqwest defaults to no total timeout: a wedged daemon (accepts TCP,
        // never responds) would hang every CLI command forever. 120s bounds
        // each API call while still covering legitimate long requests
        // (batch two-phase restart waits up to 30s server-side);
        // `wait_for_status` polls across calls with its own --timeout budget.
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    Ok(client)
}

/// Build an API client for a `--server` / config value (`http(s)://` or `unix://`).
pub fn build_api_client(server: &str, token: Option<&String>) -> anyhow::Result<ApiClient> {
    let (_, socket) = split_server(server);
    if let Some(sock) = socket {
        if sock.as_os_str().is_empty() {
            anyhow::bail!("unix:// server URL has an empty socket path");
        }
        Ok(ApiClient::Unix(Box::new(UnixHttpClient {
            client: hyper_util::client::legacy::Client::builder(
                hyper_util::rt::TokioExecutor::new(),
            )
            .build(hyperlocal::UnixConnector),
            socket: sock,
            token: token.cloned(),
        })))
    } else {
        Ok(ApiClient::Http(build_client(token)?))
    }
}

/// Verify credentials against a server (POST /api/v1/auth/login).
pub async fn verify_credentials(server: &str, token: &str) -> anyhow::Result<()> {
    let client = build_api_client(server, Some(&token.to_string()))?;
    let (base, _) = split_server(server);
    let url = format!("{}/api/v1/auth/login", base.trim_end_matches('/'));
    let resp = client.post(&url).send().await?;

    match resp.status() {
        reqwest::StatusCode::OK => Ok(()),
        reqwest::StatusCode::UNAUTHORIZED => {
            let body = resp.text().await.unwrap_or_default();
            let detail = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| {
                    v.get("message")
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
                .filter(|m| !m.is_empty() && m != "unauthorized");
            if let Some(msg) = detail {
                Err(anyhow::anyhow!("Login failed: {msg}"))
            } else {
                Err(anyhow::anyhow!("Login failed: invalid token."))
            }
        }
        reqwest::StatusCode::NOT_FOUND => Err(anyhow::anyhow!(
            "Login endpoint unavailable: this server ({server}) returned 404 for /api/v1/auth/login."
        )),
        status => Err(anyhow::anyhow!("Login failed: server returned {status}.")),
    }
}

/// Best-effort server logout (ends sticky root `auth_secret` session when applicable).
pub async fn server_logout(server: &str, token: &str) -> anyhow::Result<()> {
    let client = build_api_client(server, Some(&token.to_string()))?;
    let (base, _) = split_server(server);
    let url = format!("{}/api/v1/auth/logout", base.trim_end_matches('/'));
    let resp = client.post(&url).send().await?;
    if resp.status().is_success() || resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Ok(());
    }
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(());
    }
    Err(anyhow::anyhow!(
        "Logout request failed: server returned {}.",
        resp.status()
    ))
}

/// Resolve target to program IDs. `target` is `all`, `@group`, or a name/id.
pub async fn resolve_targets(
    client: &ApiClient,
    base_url: &str,
    target: &str,
) -> anyhow::Result<Vec<Uuid>> {
    Ok(resolve_target_details(client, base_url, target)
        .await?
        .into_iter()
        .map(|p| p.id)
        .collect())
}

/// Resolve target to full `ProgramSummary` details (IDs + names + groups),
/// mirroring [`resolve_targets`] filtering but keeping names for previews.
pub async fn resolve_target_details(
    client: &ApiClient,
    base_url: &str,
    target: &str,
) -> anyhow::Result<Vec<ProgramSummary>> {
    let url = format!("{}/api/v1/programs", base_url);
    let resp = client.get(&url).send().await?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(anyhow::anyhow!(
            "Unauthorized. Run `super login`, or pass --token / set SUPER_TOKEN."
        ));
    }
    let programs: Vec<ProgramSummary> = resp.json().await?;

    if target == "all" {
        if programs.is_empty() {
            return Err(anyhow::anyhow!("No programs found on server."));
        }
        return Ok(programs);
    }

    if let Some(group_name) = target.strip_prefix('@') {
        let matched: Vec<ProgramSummary> = programs
            .into_iter()
            .filter(|p| p.group.as_deref() == Some(group_name))
            .collect();
        if matched.is_empty() {
            return Err(anyhow::anyhow!(
                "No programs found in group '@{group_name}'"
            ));
        }
        return Ok(matched);
    }

    let matches: Vec<_> = programs
        .into_iter()
        .filter(|p| p.name == target || p.id.to_string().starts_with(target))
        .collect();

    match matches.len() {
        0 => Err(anyhow::anyhow!("Program not found: '{target}'")),
        1 => Ok(matches),
        _ => {
            let mut msg = format!("Ambiguous target '{target}'. Found multiple matches:");
            for p in &matches {
                msg.push_str(&format!("\n   {} ({})", p.id, p.name));
            }
            msg.push_str("\nPlease be more specific.");
            Err(anyhow::anyhow!("{msg}"))
        }
    }
}

/// Outcome of classifying a `Stopped` state observed while waiting for
/// `Up` / `Healthy` / `Restarted`.
enum StoppedOutcome {
    /// Exited with an expected exit code during this operation.
    Clean(i32),
    /// Exited unexpectedly during this operation.
    Failed(String),
    /// No exit event attributed to this operation (e.g. a `pre_start` hook is
    /// still running and the program has not spawned yet): keep polling.
    StillStarting,
}

/// Exit-event watermark captured before an action is issued, so an exit that
/// predates the action is not mistaken for its outcome. Timestamps come from
/// the daemon's event store (same clock as the events read later), so skewed
/// CLI-host clocks do not matter.
#[derive(Debug, Clone, Copy)]
pub enum ExitBaseline {
    /// The daemon was queried and had no exit event for this program yet:
    /// any exit event observed later belongs to this action.
    NoPriorEvent,
    /// The newest exit event recorded before this action.
    At(u64),
    /// The daemon could not be queried — cannot attribute exits, so fall back
    /// to plain status polling.
    Unknown,
}

/// Query the newest exit-type lifecycle event for a program.
async fn latest_exit_event(
    client: &ApiClient,
    base_url: &str,
    id: Uuid,
) -> Option<common::ProgramEventRecord> {
    let url = format!(
        "{}/api/v1/programs/{}/events?limit=20&sort_by=time&order=desc",
        base_url, id
    );
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let events: Vec<common::ProgramEventRecord> = resp.json().await.ok()?;
    events.into_iter().find(|e| {
        matches!(
            e.event.as_str(),
            "process_exit" | "process_fatal" | "process_backoff" | "cron_exit"
        )
    })
}

/// Capture the exit-event watermark for a program before acting on it.
pub async fn capture_exit_baseline(client: &ApiClient, base_url: &str, id: Uuid) -> ExitBaseline {
    let url = format!(
        "{}/api/v1/programs/{}/events?limit=20&sort_by=time&order=desc",
        base_url, id
    );
    let Ok(resp) = client.get(&url).send().await else {
        return ExitBaseline::Unknown;
    };
    if !resp.status().is_success() {
        return ExitBaseline::Unknown;
    }
    let Ok(events) = resp.json::<Vec<common::ProgramEventRecord>>().await else {
        return ExitBaseline::Unknown;
    };
    match events.into_iter().find(|e| {
        matches!(
            e.event.as_str(),
            "process_exit" | "process_fatal" | "process_backoff" | "cron_exit"
        )
    }) {
        Some(ev) => ExitBaseline::At(ev.ts_ms),
        None => ExitBaseline::NoPriorEvent,
    }
}

/// Decide whether an exit event recorded after `baseline` represents a clean
/// one-shot completion (exit code in `expected_exitcodes`) or a failure.
/// `None` means the event predates the action and cannot be attributed.
fn classify_exit_event(
    ev: &common::ProgramEventRecord,
    expected_exitcodes: &[i32],
    baseline: ExitBaseline,
) -> StoppedOutcome {
    let threshold = match baseline {
        ExitBaseline::Unknown => return StoppedOutcome::StillStarting,
        ExitBaseline::NoPriorEvent => None,
        ExitBaseline::At(ts) => Some(ts),
    };
    if let Some(ts) = threshold
        && ev.ts_ms <= ts
    {
        // Stale event from before this operation (e.g. a pre_start hook is
        // still running and the program has not been spawned yet).
        return StoppedOutcome::StillStarting;
    }
    match ev.event.as_str() {
        "process_exit" | "cron_exit" => match ev.exit_code {
            Some(code) if expected_exitcodes.contains(&code) => StoppedOutcome::Clean(code),
            Some(code) => StoppedOutcome::Failed(format!(
                "exited with code {code} (expected {expected_exitcodes:?})"
            )),
            None => StoppedOutcome::Failed(format!(
                "terminated by signal {}{}",
                ev.signal
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "?".into()),
                if ev.msg.is_empty() {
                    String::new()
                } else {
                    format!(": {}", ev.msg)
                }
            )),
        },
        "process_fatal" => StoppedOutcome::Failed(format!(
            "entered Fatal{}",
            if ev.msg.is_empty() {
                String::new()
            } else {
                format!(": {}", ev.msg)
            }
        )),
        _ => StoppedOutcome::StillStarting,
    }
}

/// Decide whether a `Stopped` state is a clean one-shot completion or a failure,
/// using the exit event recorded after `baseline` was captured.
async fn classify_stopped(
    client: &ApiClient,
    base_url: &str,
    id: Uuid,
    info: &ProgramInfo,
    baseline: ExitBaseline,
) -> StoppedOutcome {
    let Some(ev) = latest_exit_event(client, base_url, id).await else {
        return StoppedOutcome::StillStarting;
    };
    classify_exit_event(&ev, &info.config.exitcodes, baseline)
}

/// Poll until target status is reached.
///
/// `baseline` is the exit-event watermark captured before the triggering
/// action (start / restart) was issued. It lets a `Stopped` state during an
/// `Up`/`Healthy`/`Restarted` wait be reported immediately as success
/// (one-shot program exited cleanly with an expected code) or failure, instead
/// of polling until the timeout.
pub async fn wait_for_status(
    client: &ApiClient,
    base_url: &str,
    id: Uuid,
    target: WaitTarget,
    timeout_sec: u64,
    baseline: ExitBaseline,
) -> anyhow::Result<()> {
    let start_time = Instant::now();
    let timeout = Duration::from_secs(timeout_sec);
    let url = format!("{}/api/v1/programs/{}", base_url, id);

    print!("   Verifying status...");
    let _ = std::io::stdout().flush();

    loop {
        if start_time.elapsed() > timeout {
            println!();
            return Err(anyhow::anyhow!(
                "Timeout: Status did not change within {}s.",
                timeout_sec
            ));
        }

        let resp = client.get(&url).send().await?;
        if !resp.status().is_success() {
            println!();
            return Err(anyhow::anyhow!("API Error during verification."));
        }
        let info: ProgramInfo = resp.json().await?;
        let current_state = info.state;
        let current_pid = info.pid;

        // A program that already exited (one-shot job) does not reach
        // Running/Healthy again. Resolve the outcome from the exit event so we
        // neither hang until the timeout nor report a false failure.
        if current_state == ProcessStatus::Stopped && !matches!(target, WaitTarget::Down) {
            match classify_stopped(client, base_url, id, &info, baseline).await {
                StoppedOutcome::Clean(code) => {
                    println!(" Confirmed (exited cleanly with code {code}).");
                    return Ok(());
                }
                StoppedOutcome::Failed(reason) => {
                    println!(" Failed (Stopped: {reason}).");
                    return Err(anyhow::anyhow!("Process stopped: {reason}"));
                }
                StoppedOutcome::StillStarting => {} // e.g. pre_start hook pending
            }
        }

        match target {
            WaitTarget::Up => {
                match current_state {
                    ProcessStatus::Running | ProcessStatus::Healthy => {
                        println!(" Confirmed (Running, PID: {:?}).", current_pid.unwrap_or(0));
                        return Ok(());
                    }
                    ProcessStatus::Fatal => {
                        println!(" Failed (Crashed/Fatal).");
                        return Err(anyhow::anyhow!("Process crashed immediately."));
                    }
                    ProcessStatus::Backoff => {
                        println!(" Unstable (Backoff).");
                        return Err(anyhow::anyhow!("Process is restarting (Backoff)."));
                    }
                    _ => {} // Waiting, Starting, etc.
                }
            }
            WaitTarget::Healthy => {
                match current_state {
                    ProcessStatus::Healthy => {
                        println!(" Confirmed (Healthy).");
                        return Ok(());
                    }
                    ProcessStatus::Fatal => {
                        println!(" Failed (Crashed/Fatal).");
                        return Err(anyhow::anyhow!("Process crashed before becoming healthy."));
                    }
                    ProcessStatus::Backoff => {
                        println!(" Unstable (Backoff).");
                        return Err(anyhow::anyhow!("Process is restarting (Backoff)."));
                    }
                    _ => {} // Waiting, Starting, Running (not yet healthy) etc.
                }
            }
            WaitTarget::Down => {
                if current_state == ProcessStatus::Stopped {
                    println!(" Confirmed (Stopped).");
                    return Ok(());
                }
            }
            WaitTarget::Restarted(old_pid) => {
                if matches!(current_state, ProcessStatus::Fatal | ProcessStatus::Backoff) {
                    println!(" Failed (Crashed during restart).");
                    return Err(anyhow::anyhow!("Process crashed during restart."));
                }

                if matches!(
                    current_state,
                    ProcessStatus::Running | ProcessStatus::Healthy
                ) {
                    match (old_pid, current_pid) {
                        (Some(old), Some(new)) if old != new => {
                            println!(" Confirmed (Restarted, PID: {} -> {}).", old, new);
                            return Ok(());
                        }
                        (None, Some(new)) => {
                            println!(" Confirmed (Started, PID: {}).", new);
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Stream logs over WebSocket. `base_url` is the http(s) base; when
/// `socket_path` is set the WebSocket handshake runs over the Unix socket.
pub async fn monitor_logs(
    base_url: &str,
    socket_path: Option<&Path>,
    id: Uuid,
    token_query: &str,
) -> anyhow::Result<()> {
    use futures_util::stream::Stream;
    use tokio_tungstenite::tungstenite::{Error as WsError, Message};

    let ws_base = base_url
        .replace("http://", "ws://")
        .replace("https://", "wss://");
    let ws_url = format!("{}/ws?id={}{}", ws_base, id, token_query);

    println!("Connecting to logs for {}...", id);
    // Parse first so a malformed URL fails here with a clear error; tungstenite
    // 0.29 takes `&str` (no `IntoClientRequest` for `reqwest::Url`).
    let url = Url::parse(&ws_url)?;

    let (ws_stream, resp) = if let Some(sock) = socket_path {
        let stream = tokio::net::UnixStream::connect(sock).await?;
        let (s, r) = tokio_tungstenite::client_async(url.as_str(), stream).await?;
        let stream: Box<dyn Stream<Item = Result<Message, WsError>> + Send + Unpin> = Box::new(s);
        (stream, r)
    } else {
        let (s, r) = connect_async(url.as_str()).await?;
        let stream: Box<dyn Stream<Item = Result<Message, WsError>> + Send + Unpin> = Box::new(s);
        (stream, r)
    };
    let mut ws_stream = ws_stream;

    println!("Connected (Status: {})", resp.status());
    println!("---------------------------------------------------");

    while let Some(msg) = ws_stream.next().await {
        let msg = msg?;
        if msg.is_text() {
            let text = msg.to_text()?;
            if let Ok(ws_msg) = serde_json::from_str::<WsMessage>(text) {
                match ws_msg {
                    WsMessage::Log { source, line, .. } => {
                        let prefix = if source == "stderr" { "[ERR]" } else { "[OUT]" };
                        println!("{} {}", prefix, line);
                    }
                    WsMessage::StatusChange { status, .. } => {
                        println!("[SYS] Status changed to: {:?}", status);
                    }
                }
            }
        } else if msg.is_close() {
            println!("Server closed connection.");
            break;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "super-cli-{tag}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discover_ignores_missing_path() {
        let dir = temp_dir("missing");
        // Call the path helper directly — do not mutate SUPER_ROOT. Other
        // modules in this binary (e.g. check::tests) also touch that env var.
        assert_eq!(discover_socket_at(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discover_ignores_plain_file_and_symlink() {
        let dir = temp_dir("plain");
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::write(dir.join("run/superd.sock"), b"not a socket").unwrap();
        assert_eq!(discover_socket_at(&dir), None);

        std::fs::remove_file(dir.join("run/superd.sock")).unwrap();
        std::os::unix::fs::symlink("/tmp/nonexistent-target", dir.join("run/superd.sock")).unwrap();
        assert_eq!(discover_socket_at(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discover_accepts_real_socket() {
        let dir = temp_dir("real");
        std::fs::create_dir_all(dir.join("run")).unwrap();
        let sock_path = dir.join("run/superd.sock");
        // A bound UnixListener leaves a real socket file at the path. Some
        // sandboxes deny AF_UNIX bind entirely; skip rather than fail there.
        let listener = match std::os::unix::net::UnixListener::bind(&sock_path) {
            Ok(l) => l,
            Err(e)
                if e.kind() == std::io::ErrorKind::PermissionDenied
                    || e.raw_os_error() == Some(libc::EOPNOTSUPP) =>
            {
                let _ = std::fs::remove_dir_all(&dir);
                return;
            }
            Err(e) => panic!("bind unix socket: {e}"),
        };
        assert_eq!(discover_socket_at(&dir), Some(sock_path));
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- classify_exit_event (wait --wait Stopped terminal-state handling) ---

    fn ev(
        event: &str,
        ts_ms: u64,
        code: Option<i32>,
        signal: Option<i32>,
    ) -> common::ProgramEventRecord {
        common::ProgramEventRecord {
            ts: ts_ms / 1000,
            ts_ms,
            program_id: None,
            program_name: None,
            event: event.into(),
            exit_code: code,
            signal,
            retry_count: None,
            duration_secs: None,
            msg: String::new(),
        }
    }

    #[test]
    fn clean_one_shot_exit_with_expected_code_is_success() {
        let e = ev("process_exit", 2000, Some(0), None);
        match classify_exit_event(&e, &[0], ExitBaseline::At(1000)) {
            StoppedOutcome::Clean(code) => assert_eq!(code, 0),
            _ => panic!("expected Clean"),
        }
    }

    #[test]
    fn exit_with_unexpected_code_is_failure() {
        let e = ev("process_exit", 2000, Some(3), None);
        match classify_exit_event(&e, &[0], ExitBaseline::At(1000)) {
            StoppedOutcome::Failed(msg) => assert!(msg.contains("code 3"), "{msg}"),
            _ => panic!("expected Failed"),
        }
    }

    #[test]
    fn signal_exit_is_failure_with_signal_in_message() {
        let e = ev("process_exit", 2000, None, Some(15));
        match classify_exit_event(&e, &[0], ExitBaseline::At(1000)) {
            StoppedOutcome::Failed(msg) => assert!(msg.contains("15"), "{msg}"),
            _ => panic!("expected Failed"),
        }
    }

    #[test]
    fn exit_before_baseline_is_not_attributed_to_this_action() {
        // A pre_start hook is still running, so the only exit event on record
        // predates this start: keep polling instead of reporting the stale exit.
        let e = ev("process_exit", 999, Some(0), None);
        assert!(matches!(
            classify_exit_event(&e, &[0], ExitBaseline::At(1000)),
            StoppedOutcome::StillStarting
        ));
    }

    #[test]
    fn no_prior_event_baseline_still_classifies_first_exit() {
        let e = ev("process_exit", 2000, Some(0), None);
        assert!(matches!(
            classify_exit_event(&e, &[0], ExitBaseline::NoPriorEvent),
            StoppedOutcome::Clean(0)
        ));
    }

    #[test]
    fn unknown_baseline_never_guesses() {
        let e = ev("process_exit", 2000, Some(0), None);
        assert!(matches!(
            classify_exit_event(&e, &[0], ExitBaseline::Unknown),
            StoppedOutcome::StillStarting
        ));
    }

    #[test]
    fn process_fatal_is_failure() {
        let e = ev("process_fatal", 2000, None, None);
        assert!(matches!(
            classify_exit_event(&e, &[0], ExitBaseline::At(1000)),
            StoppedOutcome::Failed(_)
        ));
    }
}
