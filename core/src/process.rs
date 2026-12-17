use common::ProgramConfig;
#[cfg(unix)]
use nix::unistd::User;
use std::collections::HashMap;
use std::process::Stdio;
use tokio::process::{Child, Command};

/// Target identity for `config.user`, resolved in the parent process before
/// fork. NSS lookups (`User::from_name`, `getgrouplist`) may allocate or load
/// modules and must not run in the post-fork child of a multithreaded daemon.
#[cfg(unix)]
struct TargetUser {
    #[allow(dead_code)]
    username: std::ffi::CString,
    uid: u32,
    gid: u32,
    /// Precomputed supplementary groups (Linux). `None` falls back to
    /// `initgroups()` in the child on platforms without `getgrouplist` (Apple).
    groups: Option<Vec<libc::gid_t>>,
}

#[cfg(unix)]
fn resolve_target_user(username: &str) -> anyhow::Result<TargetUser> {
    let user = User::from_name(username)?
        .ok_or_else(|| anyhow::anyhow!("User '{}' not found on this system", username))?;
    let name =
        std::ffi::CString::new(username).map_err(|_| anyhow::anyhow!("Invalid username string"))?;
    #[cfg(target_os = "linux")]
    let groups = Some(
        nix::unistd::getgrouplist(&name, user.gid)?
            .into_iter()
            .map(|g| g.as_raw())
            .collect(),
    );
    #[cfg(not(target_os = "linux"))]
    let groups = None;
    Ok(TargetUser {
        username: name,
        uid: user.uid.as_raw(),
        gid: user.gid.as_raw(),
        groups,
    })
}

/// Reset OOM score for managed children on Linux. superd lowers its own
/// `oom_score_adj` to -1000 at bootstrap (daemon self-protection); that value
/// is inherited across fork/exec, which would make every managed program
/// OOM-immune — the kernel then can never kill it when it exceeds
/// `resource_limits.memory_limit`, turning the hard cap into a livelock.
/// Writing 0 raises the score (-1000 → 0), which needs no capability.
///
/// Must run before privileges are dropped: after `setuid` the process is
/// non-dumpable and `/proc/self/oom_score_adj` is no longer writable by it.
#[cfg(target_os = "linux")]
unsafe fn reset_oom_score_adj() -> std::io::Result<()> {
    // SAFETY: `open`/`write`/`close` are async-signal-safe per POSIX.
    unsafe {
        let path = c"/proc/self/oom_score_adj";
        let fd = libc::open(path.as_ptr(), libc::O_WRONLY);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let buf = b"0\n";
        let written = libc::write(fd, buf.as_ptr().cast(), buf.len());
        let err = if written != buf.len() as isize {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };
        libc::close(fd);
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

/// Build a Tokio Command from config and spawn the process.
pub fn spawn_process(
    config: &ProgramConfig,
    extra_envs: &HashMap<String, String>,
) -> anyhow::Result<Child> {
    let mut cmd = Command::new(&config.command);

    // 1. Arguments
    cmd.args(&config.args);

    // 2. Environment variables
    cmd.envs(&config.env);

    // Inject system env (SUPER_ID, SUPER_NAME, etc.)
    cmd.envs(extra_envs);

    // 3. Working directory
    if let Some(dir) = &config.cwd {
        cmd.current_dir(dir);
    }

    // 4. User switching (resolved in the parent; see `resolve_target_user`)
    #[cfg(unix)]
    let target_user = match &config.user {
        Some(username) => Some(resolve_target_user(username)?),
        None => None,
    };

    #[cfg(not(unix))]
    if let Some(username) = &config.user {
        tracing::warn!(
            "User switching (su) is not supported on non-Unix systems. Ignoring user='{}'.",
            username
        );
    }

    // New process group: child and descendants share one PGID (equals child PID).
    // Windows does not support process_group.
    #[cfg(unix)]
    cmd.process_group(0);

    // All privilege-sensitive child setup runs in one `pre_exec` closure, in
    // this order: `Command::uid()`/`gid()` are applied by std *before*
    // `pre_exec` closures run, so using them would make the closure execute as
    // the target user — `setgroups` fails with EPERM (CAP_SETGID is gone) and
    // `oom_score_adj` becomes unwritable (non-dumpable after setuid). Hence:
    //   1. reset oom_score_adj while still privileged;
    //   2. drop supplementary groups, gid, then uid.
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(move || {
            #[cfg(target_os = "linux")]
            reset_oom_score_adj()?;

            if let Some(target) = &target_user {
                // SAFETY: after fork only async-signal-safe libc calls run;
                // the group list and ids were prepared before fork (on
                // platforms without getgrouplist, initgroups runs here).
                if libc::geteuid() != target.uid || libc::getegid() != target.gid {
                    match &target.groups {
                        Some(groups) => {
                            if libc::setgroups(groups.len() as _, groups.as_ptr()) != 0 {
                                return Err(std::io::Error::last_os_error());
                            }
                        }
                        None => {
                            if libc::initgroups(target.username.as_ptr(), target.gid as _) != 0 {
                                return Err(std::io::Error::last_os_error());
                            }
                        }
                    }
                    if libc::setgid(target.gid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::setuid(target.uid) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
            }
            Ok(())
        });
    }

    // 5. Pipes
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    // 6. Daemon mode (optional)
    // cmd.kill_on_drop(false);

    let child = cmd.spawn()?;
    Ok(child)
}

#[cfg(all(test, unix))]
mod tests {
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
}
