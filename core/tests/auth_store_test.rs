//! auth.db store: config/secret round-trips, session lifecycle, single-use
//! pending state, and audit retention.

use common::{RoleRule, RuleMatch, SsoConfig, UserRole};
use super_core::auth::AuthStore;
use super_core::auth::store::{
    AUDIT_RETENTION_SECS, AuditEvent, NewApiToken, NewSession, PendingAuth, SECRET_GRACE_SECS,
};

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn config() -> SsoConfig {
    SsoConfig {
        enabled: true,
        issuer: "https://idp.example.com".into(),
        client_id: "super".into(),
        public_base_url: "https://super.example.com".into(),
        scopes: "openid profile email".into(),
        groups_claim: "groups".into(),
        token_auth_method: common::TokenAuthMethod::ClientSecretBasic,
        role_rules: vec![RoleRule {
            r#match: RuleMatch {
                sub: Some("u1".into()),
                ..Default::default()
            },
            role: UserRole::Admin,
        }],
        session_ttl_secs: 12 * 60 * 60,
        idle_timeout_secs: 60 * 60,
        allow_insecure_issuer: false,
    }
}

async fn open() -> (tempfile::TempDir, AuthStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = AuthStore::open(&dir.path().join("data/auth.db"))
        .await
        .unwrap();
    (dir, store)
}

#[tokio::test]
async fn config_round_trip_and_revision_bump() {
    let (_dir, store) = open().await;
    assert!(store.load_config().await.unwrap().is_none());
    assert_eq!(store.config_revision().await.unwrap(), 0);

    let rev1 = store.save_config(&config(), Some("root")).await.unwrap();
    let stored = store.load_config().await.unwrap().unwrap();
    assert_eq!(stored.config, config());
    assert_eq!(stored.revision, rev1);
    assert_eq!(stored.updated_by.as_deref(), Some("root"));

    let rev2 = store.save_config(&config(), None).await.unwrap();
    assert!(rev2 > rev1, "{rev2} should exceed {rev1}");
    assert_eq!(store.config_revision().await.unwrap(), rev2);
}

#[tokio::test]
async fn invalid_config_is_rejected_before_writing() {
    let (_dir, store) = open().await;
    let mut bad = config();
    bad.issuer = "http://idp.example.com".into();
    assert!(store.save_config(&bad, None).await.is_err());
    assert!(store.load_config().await.unwrap().is_none());
}

#[tokio::test]
async fn toggle_without_config_reports_missing() {
    let (_dir, store) = open().await;
    assert!(!store.set_enabled(false, None).await.unwrap());
    store.save_config(&config(), None).await.unwrap();
    assert!(store.set_enabled(false, None).await.unwrap());
    assert!(!store.load_config().await.unwrap().unwrap().config.enabled);
}

#[tokio::test]
async fn config_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.db");
    {
        let store = AuthStore::open(&path).await.unwrap();
        store.save_config(&config(), None).await.unwrap();
    }
    let store = AuthStore::open(&path).await.unwrap();
    assert_eq!(store.load_config().await.unwrap().unwrap().config, config());
}

#[cfg(unix)]
#[tokio::test]
async fn database_and_sidecars_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, store) = open().await;
    store.save_config(&config(), None).await.unwrap();
    let path = store.path().to_path_buf();
    for suffix in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let p = std::path::PathBuf::from(p);
        if p.exists() {
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{} is 0{:03o}", p.display(), mode);
        }
    }
}

#[tokio::test]
async fn secret_rotation_keeps_the_old_value_for_a_window() {
    let (_dir, store) = open().await;
    assert!(store.load_secret().await.unwrap().is_none());

    store.put_secret("first-secret").await.unwrap();
    let record = store.load_secret().await.unwrap().unwrap();
    assert_eq!(record.current(), "first-secret");
    assert_eq!(record.previous_if_valid(now()), None);

    store.put_secret("second-secret").await.unwrap();
    let record = store.load_secret().await.unwrap().unwrap();
    assert_eq!(record.current(), "second-secret");
    assert_eq!(record.previous_if_valid(now()), Some("first-secret"));
    assert_eq!(
        record.previous_if_valid(now() + SECRET_GRACE_SECS + 1),
        None,
        "grace window must close"
    );

    // Re-submitting the current value must not clobber the grace window.
    store.put_secret("second-secret").await.unwrap();
    let record = store.load_secret().await.unwrap().unwrap();
    assert_eq!(record.previous_if_valid(now()), Some("first-secret"));

    assert!(store.put_secret("short").await.is_err());
    assert!(store.put_secret("has\nnewline").await.is_err());
}

#[tokio::test]
async fn secret_debug_is_redacted() {
    let (_dir, store) = open().await;
    store.put_secret("super-secret-value").await.unwrap();
    let record = store.load_secret().await.unwrap().unwrap();
    let rendered = format!("{record:?}");
    assert!(!rendered.contains("super-secret-value"), "{rendered}");
    assert!(rendered.contains("***"), "{rendered}");
}

fn session(id: &str, hash: u8, created_at: u64) -> NewSession {
    NewSession {
        id: id.into(),
        token_sha256: vec![hash; 32],
        sub: "u1".into(),
        email: Some("ops@example.com".into()),
        name: Some("Ops".into()),
        groups_json: r#"["admins"]"#.into(),
        email_verified: true,
        return_to: "/programs".into(),
        created_at,
        expires_at: created_at + 3600,
        ip: Some("127.0.0.1".into()),
        user_agent: Some("test".into()),
    }
}

#[tokio::test]
async fn session_lifecycle() {
    let (_dir, store) = open().await;
    let created = now();
    store
        .insert_session(&session("s1", 1, created))
        .await
        .unwrap();
    store
        .insert_session(&session("s2", 2, created))
        .await
        .unwrap();
    assert_eq!(store.count_active_sessions(created).await.unwrap(), 2);

    let found = store
        .find_session_by_token_hash(&[1u8; 32])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, "s1");
    assert_eq!(found.sub, "u1");
    assert_eq!(found.groups_json, r#"["admins"]"#);
    assert!(found.email_verified);
    assert_eq!(found.return_to, "/programs");

    // Exchange tickets are single-use.
    assert!(store.mark_exchange_used(&[1u8; 32], created).await.unwrap());
    assert!(!store.mark_exchange_used(&[1u8; 32], created).await.unwrap());

    store.touch_session("s1", created + 60).await.unwrap();
    assert_eq!(
        store
            .find_session_by_token_hash(&[1u8; 32])
            .await
            .unwrap()
            .unwrap()
            .last_seen_at,
        created + 60
    );

    assert_eq!(store.list_sessions(created).await.unwrap().len(), 2);
    assert!(store.revoke_session("s2").await.unwrap());
    assert!(!store.revoke_session("s2").await.unwrap());
    assert_eq!(store.count_active_sessions(created).await.unwrap(), 1);
    assert_eq!(store.list_sessions(created).await.unwrap().len(), 1);

    // "Revoke all except me" leaves the current session alone.
    assert_eq!(store.revoke_all(Some("s1")).await.unwrap(), 0);
    assert_eq!(store.revoke_all(None).await.unwrap(), 1);
    assert_eq!(store.count_active_sessions(created).await.unwrap(), 0);
}

#[tokio::test]
async fn expired_sessions_are_not_active() {
    let (_dir, store) = open().await;
    let created = now();
    store
        .insert_session(&session("s1", 1, created))
        .await
        .unwrap();
    assert_eq!(
        store.count_active_sessions(created + 3601).await.unwrap(),
        0
    );
    assert!(
        store
            .list_sessions(created + 3601)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn pending_state_is_single_use() {
    let (_dir, store) = open().await;
    let created = now();
    store
        .insert_pending(&PendingAuth {
            state: "state-1".into(),
            nonce: "nonce-1".into(),
            verifier: "verifier-1".into(),
            return_to: "/programs".into(),
            created_at: created,
            expires_at: created + 600,
        })
        .await
        .unwrap();

    let taken = store.take_pending("state-1").await.unwrap().unwrap();
    assert_eq!(taken.nonce, "nonce-1");
    assert_eq!(taken.return_to, "/programs");
    assert!(store.take_pending("state-1").await.unwrap().is_none());
    assert!(store.take_pending("unknown").await.unwrap().is_none());
}

#[tokio::test]
async fn audit_round_trip_and_retention() {
    let (_dir, store) = open().await;
    store
        .audit(AuditEvent {
            kind: "login_success",
            sub: Some("u1"),
            email: Some("ops@example.com"),
            ip: Some("127.0.0.1"),
            ua: Some("test-agent"),
            detail: None,
        })
        .await
        .unwrap();

    let rows = store.list_audit(10, 0).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "login_success");
    assert_eq!(rows[0].sub.as_deref(), Some("u1"));

    // A "now" far enough ahead makes the row older than the retention window.
    let removed = store
        .prune_audit(now() + AUDIT_RETENTION_SECS + 1)
        .await
        .unwrap();
    assert_eq!(removed, 1);
    assert!(store.list_audit(10, 0).await.unwrap().is_empty());
}

fn api_token<'a>(id: &'a str, hash: &'a [u8], role: &'a str) -> NewApiToken<'a> {
    NewApiToken {
        id,
        token_sha256: hash,
        token_prefix: "su_abcd1234…",
        name: id,
        role,
        created_by: "tester",
        created_at: now(),
        expires_at: None,
        purpose: "automation",
    }
}

/// Named API tokens: hash-only persistence, idempotent revocation, and the
/// `has_admin_token` fact the status endpoint reports.
#[tokio::test]
async fn api_token_lifecycle() {
    let (_dir, store) = open().await;
    store
        .insert_api_token(api_token("t1", &[1; 32], "operator"))
        .await
        .unwrap();
    store
        .insert_api_token(api_token("t2", &[2; 32], "admin"))
        .await
        .unwrap();

    let rows = store.list_api_tokens().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "t1", "ordered by creation");

    // Hash lookup resolves only live tokens.
    let found = store
        .find_api_token_by_hash(&[1; 32])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, "t1");
    assert_eq!(found.role, "operator");
    assert!(
        store
            .find_api_token_by_hash(&[9; 32])
            .await
            .unwrap()
            .is_none()
    );

    // Last-used tracking.
    store.touch_api_token("t1").await.unwrap();
    let rows = store.list_api_tokens().await.unwrap();
    assert!(
        rows.iter()
            .find(|r| r.id == "t1")
            .unwrap()
            .last_used_at
            .is_some(),
        "touch records last_used_at"
    );

    // The admin-token fact flips with the last active admin token.
    assert!(store.has_active_admin_token().await.unwrap());
    assert!(store.revoke_api_token("t2").await.unwrap());
    assert!(!store.has_active_admin_token().await.unwrap());

    // Revocation is idempotent and immediately ends authentication.
    assert!(store.revoke_api_token("t1").await.unwrap());
    assert!(!store.revoke_api_token("t1").await.unwrap());
    assert!(store.list_api_tokens().await.unwrap().is_empty());
    assert!(
        store
            .find_api_token_by_hash(&[1; 32])
            .await
            .unwrap()
            .is_none()
    );
}

/// Expired tokens stay listed (so an operator can see why auth failed) but
/// never authenticate, and do not count as a live admin token.
#[tokio::test]
async fn expired_tokens_authenticate_no_longer() {
    let (_dir, store) = open().await;
    let now = now();
    store
        .insert_api_token(NewApiToken {
            id: "expired",
            token_sha256: &[3; 32],
            token_prefix: "su_deadbeef…",
            name: "expired",
            role: "admin",
            created_by: "tester",
            created_at: now - 7200,
            expires_at: Some(now - 60),
            purpose: "automation",
        })
        .await
        .unwrap();
    store
        .insert_api_token(NewApiToken {
            id: "live",
            token_sha256: &[4; 32],
            token_prefix: "su_live1234…",
            name: "live",
            role: "operator",
            created_by: "tester",
            created_at: now,
            expires_at: Some(now + 3600),
            purpose: "automation",
        })
        .await
        .unwrap();
    store
        .insert_api_token(NewApiToken {
            id: "forever",
            token_sha256: &[5; 32],
            token_prefix: "su_forever…",
            name: "forever",
            role: "admin",
            created_by: "tester",
            created_at: now,
            expires_at: None,
            purpose: "automation",
        })
        .await
        .unwrap();

    // Expired tokens remain visible in the list…
    let rows = store.list_api_tokens().await.unwrap();
    assert_eq!(rows.len(), 3);

    // …but never authenticate again.
    assert!(
        store
            .find_api_token_by_hash(&[3; 32])
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .find_api_token_by_hash(&[4; 32])
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .find_api_token_by_hash(&[5; 32])
            .await
            .unwrap()
            .is_some()
    );

    // An expired admin token does not satisfy `has_admin_token`.
    assert!(store.has_active_admin_token().await.unwrap());
    store.revoke_api_token("forever").await.unwrap();
    assert!(!store.has_active_admin_token().await.unwrap());
}

#[tokio::test]
async fn denied_identities_aggregate_by_sub_or_email() {
    let (_dir, store) = open().await;
    let event = |kind: &'static str,
                 sub: Option<&'static str>,
                 email: Option<&'static str>,
                 detail: Option<&'static str>| AuditEvent {
        kind,
        sub,
        email,
        ip: Some("10.0.0.9"),
        ua: None,
        detail,
    };

    // One identity, three attempts, last reason wins.
    store
        .audit(event(
            "login_denied",
            Some("sub-1"),
            Some("a@example.com"),
            Some("no role rule matched"),
        ))
        .await
        .unwrap();
    store
        .audit(event(
            "login_denied",
            Some("sub-1"),
            Some("a@example.com"),
            Some("no role rule matched"),
        ))
        .await
        .unwrap();
    store
        .audit(event(
            "login_denied",
            Some("sub-1"),
            Some("a@example.com"),
            Some("a role rule matched but the email is not verified at the provider"),
        ))
        .await
        .unwrap();
    // A second identity with no sub: grouped by email.
    store
        .audit(event(
            "login_denied",
            None,
            Some("b@example.com"),
            Some("no role rule matched"),
        ))
        .await
        .unwrap();
    // Successes and other kinds never leak into the view.
    store
        .audit(event(
            "login_success",
            Some("sub-1"),
            Some("a@example.com"),
            None,
        ))
        .await
        .unwrap();
    store
        .audit(event("config_changed", None, None, Some("enabled by root")))
        .await
        .unwrap();

    let rows = store.list_denied(now() - 3600, 20).await.unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let by_email = |email: &str| {
        rows.iter()
            .find(|r| r.email.as_deref() == Some(email))
            .unwrap()
    };
    let a = by_email("a@example.com");
    assert_eq!(a.sub.as_deref(), Some("sub-1"));
    assert_eq!(a.attempts, 3);
    assert_eq!(
        a.last_reason.as_deref(),
        Some("a role rule matched but the email is not verified at the provider")
    );
    let b = by_email("b@example.com");
    assert_eq!(b.sub, None);
    assert_eq!(b.attempts, 1);

    // Same-second denials tie-break by identity, so the view is stable.
    assert_eq!(rows[0].email.as_deref(), Some("a@example.com"));

    // The look-back window filters old denials out.
    assert!(
        store
            .list_denied(now() + 3600, 20)
            .await
            .unwrap()
            .is_empty()
    );

    // Limit caps the result set.
    assert_eq!(store.list_denied(now() - 3600, 1).await.unwrap().len(), 1);
}

/// Token renew rotates the hash in place: the old secret stops resolving, the
/// new one resolves, and the token keeps its identity and expiry.
#[tokio::test]
async fn renew_api_token_rotates_the_secret_in_place() {
    let (_dir, store) = open().await;
    store
        .insert_api_token(api_token("t1", &[5; 32], "operator"))
        .await
        .unwrap();

    let renewed = store
        .renew_api_token("t1", &[6; 32], "su_newtoke…", now())
        .await
        .unwrap()
        .expect("live token renews");
    assert_eq!(renewed.id, "t1");
    assert_eq!(renewed.role, "operator");
    assert_eq!(renewed.token_prefix, "su_newtoke…");
    assert_eq!(renewed.last_used_at, None);

    assert!(
        store
            .find_api_token_by_hash(&[5; 32])
            .await
            .unwrap()
            .is_none(),
        "old secret is dead"
    );
    let found = store
        .find_api_token_by_hash(&[6; 32])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, "t1");

    // Unknown / revoked ids do not renew.
    assert!(
        store
            .renew_api_token("nope", &[7; 32], "su_x…", now())
            .await
            .unwrap()
            .is_none()
    );
    store.revoke_api_token("t1").await.unwrap();
    assert!(
        store
            .renew_api_token("t1", &[8; 32], "su_y…", now())
            .await
            .unwrap()
            .is_none()
    );
}

/// `auth_secret_disabled` persists in auth.db (absent row = enabled).
#[tokio::test]
async fn auth_secret_disabled_round_trips() {
    let (_dir, store) = open().await;
    assert!(!store.auth_secret_disabled().await.unwrap());
    store.set_auth_secret_disabled(true).await.unwrap();
    assert!(store.auth_secret_disabled().await.unwrap());
    store.set_auth_secret_disabled(false).await.unwrap();
    assert!(!store.auth_secret_disabled().await.unwrap());
}
