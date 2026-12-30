use super::parse_time;

#[test]
fn parse_time_accepts_unix_dates_and_rfc3339() {
    assert_eq!(parse_time("1700000000", false).unwrap(), 1_700_000_000);
    assert_eq!(
        parse_time("2026-12-17", false).unwrap(),
        1_797_465_600 // 2026-12-17T00:00:00Z
    );
    assert_eq!(
        parse_time("2026-12-17", true).unwrap(),
        1_797_465_600 + 86_399
    );
    assert_eq!(
        parse_time("2026-12-17T08:00:00+08:00", false).unwrap(),
        1_797_465_600
    );
    assert!(parse_time("not-a-time", false).is_err());
}
