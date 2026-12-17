use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Default timeout for lifecycle hooks (`pre_start` / `post_start` /
/// `pre_stop` / `post_stop`). `ProgramHooks` has no per-hook timeout field, so
/// cap execution here: an unbounded hook awaited on the manager actor would
/// stall the whole daemon.
pub const DEFAULT_LIFECYCLE_HOOK_TIMEOUT_SECS: u64 = 30;

/// Run a hook script.
/// Returns Ok(true) on exit 0, Ok(false) on script failure or timeout.
pub async fn run_hook(
    hook_cmd: &str,
    context_envs: &HashMap<String, String>,
) -> anyhow::Result<bool> {
    run_hook_with_stdin(
        hook_cmd,
        context_envs,
        None,
        DEFAULT_LIFECYCLE_HOOK_TIMEOUT_SECS,
    )
    .await
}

/// Run a hook script, optionally piping JSON to stdin.
/// `timeout_secs`: 0 means no timeout.
pub async fn run_hook_with_stdin(
    hook_cmd: &str,
    context_envs: &HashMap<String, String>,
    stdin_json: Option<&str>,
    timeout_secs: u64,
) -> anyhow::Result<bool> {
    if hook_cmd.trim().is_empty() {
        return Ok(true);
    }

    tracing::info!("Executing Hook: '{}'", hook_cmd);

    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(hook_cmd)
        .envs(context_envs)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        // Never leak a hook child if this future is dropped/cancelled.
        .kill_on_drop(true);
    // Put the hook in its own process group so timeout handling can kill the
    // whole tree (sh + any commands it spawned) with a negative-PID signal.
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd.spawn()?;

    // The stdin write must be part of the timed future too: a hook that never
    // reads stdin would otherwise block `write_all` forever once the payload
    // exceeds the pipe buffer, bypassing the timeout entirely.
    let status = if timeout_secs > 0 {
        let res = tokio::time::timeout(
            Duration::from_secs(timeout_secs),
            wait_with_stdin(&mut child, stdin_json),
        )
        .await;
        match res {
            Ok(res) => res?,
            Err(_) => {
                tracing::warn!("Hook timed out after {}s; terminating", timeout_secs);
                terminate_hook_tree(&mut child).await;
                return Ok(false);
            }
        }
    } else {
        wait_with_stdin(&mut child, stdin_json).await?
    };

    if status.success() {
        tracing::info!("Hook finished successfully.");
        Ok(true)
    } else {
        tracing::warn!("Hook failed with exit code: {:?}", status.code());
        Ok(false)
    }
}

/// Feed optional JSON to the hook's stdin, then wait for exit.
/// BrokenPipe is ignored (the script may exit without reading stdin).
async fn wait_with_stdin(
    child: &mut tokio::process::Child,
    stdin_json: Option<&str>,
) -> std::io::Result<std::process::ExitStatus> {
    if let Some(json) = stdin_json {
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(json.as_bytes()).await
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e);
            } else if let Err(e) = stdin.write_all(b"\n").await
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(e);
            }
        }
    } else if let Some(stdin) = child.stdin.take() {
        drop(stdin);
    }
    child.wait().await
}

/// Kill a timed-out hook together with any children it spawned, then reap it.
async fn terminate_hook_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // Negative PID targets the whole process group; hooks are spawned as
        // group leaders via `process_group(0)`.
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(-(pid as i32)),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}
