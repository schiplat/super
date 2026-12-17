//! Audit-driven security alerts.
//!
//! Threshold rules (per-IP failed auth, per-IP denied-request spikes) and
//! sensitive auth events (token lifecycle, `auth_secret` retirement, SSO
//! configuration changes) raise a `SystemEvent::AuditAlert`. The alert is
//! written to the audit stream (`audit.alert`) and dispatched through the
//! installed sink — `superd` forwards it to the manager's event pipeline, so
//! OSS `[[event_hooks]]` (command or webhook) and the notify plugin receive
//! it like any other system event.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use common::SystemEvent;
use common::config::AuditSection;

#[derive(Debug, Clone)]
struct Thresholds {
    failed_logins: u32,
    failed_window: Duration,
    denied: u32,
    denied_window: Duration,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            failed_logins: 10,
            failed_window: Duration::from_secs(300),
            denied: 20,
            denied_window: Duration::from_secs(300),
        }
    }
}

static THRESHOLDS: RwLock<Option<Thresholds>> = RwLock::new(None);
static SINK: OnceLock<Arc<dyn Fn(SystemEvent) + Send + Sync>> = OnceLock::new();

/// Apply `[audit]` thresholds. Called at startup and again whenever the
/// runtime settings change them (idempotent, safe to call repeatedly).
pub fn configure(section: &AuditSection) {
    let thresholds = Thresholds {
        failed_logins: section.alert_failed_logins,
        failed_window: Duration::from_secs(section.alert_failed_logins_window_secs.max(1)),
        denied: section.alert_denied,
        denied_window: Duration::from_secs(section.alert_denied_window_secs.max(1)),
    };
    *THRESHOLDS.write().unwrap_or_else(|e| e.into_inner()) = Some(thresholds);
}

/// Install the delivery sink (daemon: forward into the manager event bus).
pub fn install_sink(sink: Arc<dyn Fn(SystemEvent) + Send + Sync>) {
    let _ = SINK.set(sink);
}

fn thresholds() -> Thresholds {
    THRESHOLDS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

#[derive(Default)]
struct State {
    failed: HashMap<String, VecDeque<Instant>>,
    denied: HashMap<String, VecDeque<Instant>>,
    last_sweep: Option<Instant>,
}

fn prune(q: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while let Some(front) = q.front() {
        if now.saturating_duration_since(*front) > window {
            q.pop_front();
        } else {
            break;
        }
    }
}

impl State {
    fn sweep(&mut self, now: Instant, cfg: &Thresholds) {
        let due = match self.last_sweep {
            Some(last) => now.saturating_duration_since(last) >= Duration::from_secs(60),
            None => true,
        };
        if !due {
            return;
        }
        self.failed.retain(|_, q| {
            prune(q, now, cfg.failed_window);
            !q.is_empty()
        });
        self.denied.retain(|_, q| {
            prune(q, now, cfg.denied_window);
            !q.is_empty()
        });
        // Hard cap on tracked keys (defense against key flooding).
        if self.failed.len() > 10_000 {
            self.failed.clear();
        }
        if self.denied.len() > 10_000 {
            self.denied.clear();
        }
        self.last_sweep = Some(now);
    }

    fn hit(
        bucket: &mut HashMap<String, VecDeque<Instant>>,
        key: &str,
        now: Instant,
        window: Duration,
        threshold: u32,
    ) -> Option<usize> {
        if threshold == 0 {
            return None;
        }
        let q = bucket.entry(key.to_string()).or_default();
        prune(q, now, window);
        q.push_back(now);
        if q.len() >= threshold as usize {
            let count = q.len();
            // Reset so the next alert needs another full threshold burst.
            q.clear();
            Some(count)
        } else {
            None
        }
    }

    fn record_failed(&mut self, key: &str, now: Instant, cfg: &Thresholds) -> Option<usize> {
        self.sweep(now, cfg);
        Self::hit(
            &mut self.failed,
            key,
            now,
            cfg.failed_window,
            cfg.failed_logins,
        )
    }

    fn record_denied(&mut self, key: &str, now: Instant, cfg: &Thresholds) -> Option<usize> {
        self.sweep(now, cfg);
        Self::hit(&mut self.denied, key, now, cfg.denied_window, cfg.denied)
    }
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn emit_alert(rule: &str, severity: &str, summary: String, detail: String) {
    let event = SystemEvent::AuditAlert {
        rule: rule.to_string(),
        severity: severity.to_string(),
        summary,
        detail,
    };
    // With a sink installed (the daemon), the manager's event pipeline logs
    // the event (event_hooks::emit -> audit) exactly once; without one (tests,
    // embedded use), log it directly so it is still recorded.
    if let Some(sink) = SINK.get() {
        sink(event);
    } else {
        crate::auth::audit::log_system_event(&event);
    }
}

/// Count one failed authentication attempt (`auth.failed` / throttled).
pub fn record_failed_auth(ip: Option<&str>) {
    let cfg = thresholds();
    if cfg.failed_logins == 0 {
        return;
    }
    let now = Instant::now();
    let key = ip.unwrap_or("unknown").to_string();
    let count = state()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .record_failed(&key, now, &cfg);
    let Some(count) = count else {
        return;
    };
    let window = cfg.failed_window.as_secs();
    emit_alert(
        "failed_login_threshold",
        "warning",
        format!("{count} failed authentication attempts from {key} within {window}s"),
        format!(
            "ip={key} window_secs={window} threshold={}",
            cfg.failed_logins
        ),
    );
}

/// Count one denied request (`auth.denied`: RBAC or role-rule rejection).
pub fn record_denied(ip: Option<&str>, actor: Option<&str>, path: &str) {
    let cfg = thresholds();
    if cfg.denied == 0 {
        return;
    }
    let now = Instant::now();
    let key = ip.unwrap_or("unknown").to_string();
    let count = state()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .record_denied(&key, now, &cfg);
    let Some(count) = count else {
        return;
    };
    let window = cfg.denied_window.as_secs();
    emit_alert(
        "denied_spike",
        "warning",
        format!("{count} denied requests from {key} within {window}s"),
        format!(
            "ip={key} window_secs={window} threshold={} actor={} path={path}",
            cfg.denied,
            actor.unwrap_or("-")
        ),
    );
}

/// Raise an alert for a security-relevant `auth_events` kind. Other kinds are
/// ignored (they remain in the audit stream without a notification).
pub fn on_auth_event(kind: &str, detail: Option<&str>) {
    let (rule, severity) = match kind {
        "token_created" => ("token_created", "info"),
        "token_renewed" => ("token_renewed", "info"),
        "token_revoked" => ("token_revoked", "info"),
        "token_role_changed" => ("token_role_changed", "warning"),
        "auth_secret_disabled" => ("auth_secret_disabled", "warning"),
        "config_changed" | "gate_changed" | "secret_rotated" => ("sso_config_changed", "warning"),
        _ => return,
    };
    let detail = detail.unwrap_or("").trim().to_string();
    let summary = if detail.is_empty() {
        kind.to_string()
    } else {
        format!("{kind}: {detail}")
    };
    emit_alert(rule, severity, summary, detail);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(failed: u32, failed_secs: u64, denied: u32, denied_secs: u64) -> Thresholds {
        Thresholds {
            failed_logins: failed,
            failed_window: Duration::from_secs(failed_secs),
            denied,
            denied_window: Duration::from_secs(denied_secs),
        }
    }

    #[test]
    fn failed_logins_alert_at_threshold_and_reset() {
        let mut state = State::default();
        let cfg = cfg(3, 300, 0, 300);
        let now = Instant::now();
        assert_eq!(state.record_failed("1.2.3.4", now, &cfg), None);
        assert_eq!(state.record_failed("1.2.3.4", now, &cfg), None);
        assert_eq!(state.record_failed("1.2.3.4", now, &cfg), Some(3));
        // Reset: the next failure starts a new burst.
        assert_eq!(state.record_failed("1.2.3.4", now, &cfg), None);
        // A different IP has its own bucket.
        assert_eq!(state.record_failed("5.6.7.8", now, &cfg), None);
    }

    #[test]
    fn failures_outside_the_window_do_not_count() {
        let mut state = State::default();
        let cfg = cfg(2, 60, 0, 60);
        let t0 = Instant::now();
        assert_eq!(state.record_failed("ip", t0, &cfg), None);
        let t1 = t0 + Duration::from_secs(61);
        assert_eq!(state.record_failed("ip", t1, &cfg), None);
        assert_eq!(state.record_failed("ip", t1, &cfg), Some(2));
    }

    #[test]
    fn denied_spike_uses_its_own_threshold() {
        let mut state = State::default();
        let cfg = cfg(0, 300, 2, 300);
        let now = Instant::now();
        assert_eq!(state.record_failed("ip", now, &cfg), None);
        assert_eq!(state.record_denied("ip", now, &cfg), None);
        assert_eq!(state.record_denied("ip", now, &cfg), Some(2));
    }

    #[test]
    fn zero_threshold_disables_the_rule() {
        let mut state = State::default();
        let cfg = cfg(0, 300, 0, 300);
        let now = Instant::now();
        for _ in 0..50 {
            assert_eq!(state.record_failed("ip", now, &cfg), None);
            assert_eq!(state.record_denied("ip", now, &cfg), None);
        }
    }
}
