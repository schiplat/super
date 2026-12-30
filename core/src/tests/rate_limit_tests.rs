use super::*;
use std::net::Ipv4Addr;

#[test]
fn limits_are_per_ip_and_bucket() {
    let a = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    let b = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
    for _ in 0..Bucket::Login.limit() {
        assert!(allow(a, Bucket::Login));
    }
    assert!(!allow(a, Bucket::Login), "limit must bite");
    assert!(allow(b, Bucket::Login), "other IPs are unaffected");
    assert!(allow(a, Bucket::Callback), "buckets are independent");
}
