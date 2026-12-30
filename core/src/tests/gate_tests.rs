//! Core auth gate selection: exactly one gate, with a deliberate precedence.

use super::AuthGate;

#[test]
fn signet_beats_the_static_secret() {
    // Enabling SSO is what switches the long-lived shared secret off; leaving
    // it dormant in conf/super.toml is the break-glass fallback, not a second
    // simultaneous gate.
    assert_eq!(AuthGate::resolve(Some("secret"), true), AuthGate::Sso);
    assert_eq!(AuthGate::resolve(None, true), AuthGate::Sso);
}

#[test]
fn no_secret_means_open() {
    assert_eq!(AuthGate::resolve(None, false), AuthGate::None);
    assert_eq!(AuthGate::resolve(Some(""), false), AuthGate::None);
    assert_eq!(AuthGate::resolve(Some("   "), false), AuthGate::None);
    assert!(!AuthGate::None.requires_auth());
}

#[test]
fn non_empty_secret_activates() {
    assert_eq!(
        AuthGate::resolve(Some("my-secret"), false),
        AuthGate::CoreSecret
    );
    assert_eq!(
        AuthGate::resolve(Some("  padded  "), false),
        AuthGate::CoreSecret
    );
    assert!(AuthGate::CoreSecret.requires_auth());
}

#[test]
fn every_gate_but_none_requires_auth() {
    assert!(AuthGate::Sso.requires_auth());
    assert!(AuthGate::CoreSecret.requires_auth());
    assert!(!AuthGate::None.requires_auth());
}
