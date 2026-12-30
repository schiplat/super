//! Coarse RBAC for the core API.
//!
//! Core auth historically had exactly one identity (root/Admin), so handlers
//! never checked permissions. SSO sessions can be Viewer/Operator, so the
//! middleware has to enforce a policy or the roles would be decorative.
//!
//! The policy is deliberately coarse and centralized: read-only requests need
//! any session, mutations need Operator, and the few destructive/admin
//! endpoints need Admin. Fine-grained rules (per program, per action) are
//! intentionally out of scope for the core floor.

use axum::http::Method;
use common::UserRole;

fn rank(role: &UserRole) -> u8 {
    match role {
        UserRole::Viewer => 0,
        UserRole::Operator => 1,
        UserRole::Admin => 2,
    }
}

/// Minimum role for a request. Anything not listed as admin and not a
/// read-only method is a mutation.
pub fn required_role(method: &Method, path: &str) -> UserRole {
    // Logging out must never require more than the session that is being
    // revoked, or a demoted user could not end their own session.
    if path == "/api/v1/auth/logout" {
        return UserRole::Viewer;
    }
    // Approving a CLI sign-in issues a session for the approver's own role, so
    // every authenticated role may do it (the CLI is then bound to that role).
    if path == "/api/v1/auth/oidc/cli/approve" {
        return UserRole::Viewer;
    }
    // Self-service token renew: any role may renew their own token (the handler
    // enforces ownership); Admin may renew any token. Revoke stays Admin-only.
    if *method == Method::POST
        && path.starts_with("/api/v1/auth/tokens/")
        && path.ends_with("/renew")
    {
        return UserRole::Viewer;
    }
    if path.starts_with("/api/v1/auth/oidc/")
        // Token management is admin-only: a lower-privileged token must
        // neither enumerate nor mint credentials (buz denies its identity
        // plane to API tokens for the same reason).
        || path.starts_with("/api/v1/auth/tokens")
        // Retiring the static break-glass secret changes who can sign in.
        || path.starts_with("/api/v1/auth/secret/")
        // The audit stream is admin-only: reading it reveals every identity
        // and operation.
        || path == "/api/v1/audit"
        || path.starts_with("/api/v1/audit/")
        // Branding writes change what every operator sees.
        || path.starts_with("/api/v1/branding")
        // Runtime settings control auth throttling, audit retention/alerts,
        // and process lifecycle behavior.
        || path == "/api/v1/settings"
        || path == "/api/v1/system/shutdown"
        || path == "/api/v1/system/reload"
    {
        return UserRole::Admin;
    }
    match *method {
        Method::GET | Method::HEAD | Method::OPTIONS => UserRole::Viewer,
        _ => UserRole::Operator,
    }
}

pub fn is_allowed(role: &UserRole, method: &Method, path: &str) -> bool {
    rank(role) >= rank(&required_role(method, path))
}

/// Read endpoints whose response exposes security-relevant material: the
/// credential inventory, the auth audit trail, SSO config/sessions, the
/// exported stack config, and program logs. Reads are normally not audited;
/// these are, so "who looked at the audit trail / token list / logs" is
/// answerable from the audit stream.
pub fn is_sensitive_read(method: &Method, path: &str) -> bool {
    if *method != Method::GET {
        return false;
    }
    path == "/api/v1/auth/tokens"
        || path == "/api/v1/auth/oidc/config"
        || path == "/api/v1/auth/oidc/sessions"
        || path == "/api/v1/auth/oidc/audit"
        || path.starts_with("/api/v1/auth/oidc/audit/")
        || path == "/api/v1/stack"
        || (path.starts_with("/api/v1/programs/") && path.ends_with("/logs"))
        || path == "/api/v1/audit"
        || path.starts_with("/api/v1/audit/")
        // Effective runtime settings (including which values are overridden).
        || path == "/api/v1/settings"
        // Notify plugin config: webhook URLs and channel secrets.
        || path == "/api/v1/system/notify"
}

#[cfg(test)]
#[path = "../tests/policy_tests.rs"]
mod tests;
