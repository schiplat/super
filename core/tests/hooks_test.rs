use std::collections::HashMap;
use super_core::hooks;

#[tokio::test]
async fn test_hook_execution() {
    // 1. Basic execution
    let res = hooks::run_hook("echo 'hello world'", &HashMap::new()).await;
    assert!(res.is_ok());
    assert!(res.unwrap()); // Success

    // 2. Script failure
    let res = hooks::run_hook("exit 1", &HashMap::new()).await;
    assert!(res.is_ok());
    assert!(!res.unwrap()); // Failed (Ok with false, not Err — Err means execution error)
}

#[tokio::test]
async fn test_hook_env_injection() {
    let mut envs = HashMap::new();
    envs.insert("SUPER_TEST_VAR".to_string(), "secret_value".to_string());

    // 3. Verify environment variable injection
    // Script exits 0 if the env var is set, otherwise exit 1
    let script = r#"
        if [ "$SUPER_TEST_VAR" = "secret_value" ]; then
            exit 0
        else
            exit 1
        fi
    "#;

    let res = hooks::run_hook(script, &envs).await.unwrap();
    assert!(res, "Hook should detect injected environment variable");
}

#[tokio::test]
async fn hook_timeout_kills_child_process() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("hook.pid");
    let script = format!("echo $$ > {}; sleep 30", pid_file.display());

    let started = std::time::Instant::now();
    let ok = hooks::run_hook_with_stdin(&script, &HashMap::new(), None, 1)
        .await
        .expect("hook timeout should be Ok(false), not Err");
    assert!(!ok, "timed-out hook must report failure");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "hook timeout must be enforced"
    );

    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
    assert!(!alive, "timed-out hook process {pid} must be terminated");
}

#[tokio::test]
async fn hook_timeout_applies_while_writing_large_stdin() {
    // Larger than the OS pipe buffer (~64 KiB): a hook that never reads stdin
    // must still be terminated by the timeout instead of blocking write_all.
    let payload = "x".repeat(512 * 1024);
    let started = std::time::Instant::now();
    let ok = hooks::run_hook_with_stdin("sleep 30", &HashMap::new(), Some(&payload), 1)
        .await
        .expect("large-stdin hook timeout should be Ok(false), not Err");
    assert!(!ok, "timed-out hook must report failure");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "timeout must cover the stdin write"
    );
}
