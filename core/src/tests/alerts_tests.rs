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
