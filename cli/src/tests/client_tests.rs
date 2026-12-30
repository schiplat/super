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
