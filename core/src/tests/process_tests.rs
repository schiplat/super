use super::*;

fn config_for_user(user: &str, script: &str) -> ProgramConfig {
    serde_json::from_value(serde_json::json!({
        "name": "user-switch-test",
        "command": "/bin/sh",
        "args": ["-c", script],
        "user": user,
        "created_at": 0,
        "updated_at": 0,
    }))
    .expect("valid ProgramConfig json")
}

#[test]
fn unknown_user_is_rejected_before_spawn() {
    let cfg = config_for_user("super-no-such-user-xyz", "id -u");
    let err = spawn_process(&cfg, &HashMap::new()).expect_err("unknown user must fail");
    assert!(
        err.to_string().contains("not found on this system"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn switches_to_nobody_and_resets_oom_score_adj() {
    // Requires root (setuid/setgroups) and a `nobody` account; skip elsewhere.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let Some(nobody) = User::from_name("nobody").expect("nss lookup") else {
        return;
    };
    let cfg = config_for_user("nobody", "id -u; id -g; cat /proc/self/oom_score_adj");
    let child = spawn_process(&cfg, &HashMap::new()).expect("spawn as nobody");
    let out = child.wait_with_output().await.expect("wait");
    assert!(
        out.status.success(),
        "status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().map(str::trim).collect();
    assert_eq!(lines[0], nobody.uid.as_raw().to_string(), "uid");
    assert_eq!(lines[1], nobody.gid.as_raw().to_string(), "gid");
    #[cfg(target_os = "linux")]
    assert_eq!(lines[2], "0", "oom_score_adj should be reset to 0");
}
