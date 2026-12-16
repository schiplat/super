//! Core `/api/v1/auth/*` routes — the single auth implementation for OSS and licensed mode.

use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use common::UserContext;
use serde::Deserialize;
use serde_json::json;

use super::AuthGate;
use super::middleware::{AuthState, extract_token};
use super::sso::runtime::now_secs;
use crate::auth::store::{AuditEvent, NewApiToken};

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "status": "error", "message": "not found" })),
    )
        .into_response()
}

fn server_error() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "status": "error", "message": "internal server error" })),
    )
        .into_response()
}

fn bad_request(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "status": "error", "message": message })),
    )
        .into_response()
}

fn forbidden(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "status": "error", "message": message })),
    )
        .into_response()
}

async fn login(State(_auth): State<AuthState>) -> impl IntoResponse {
    // Middleware already verified the credential before we get here.
    (StatusCode::OK, Json(serde_json::json!({ "status": "ok" })))
}

/// Revoking the caller's own session must work for every role, hence the
/// special case in the RBAC policy.
async fn logout(State(state): State<AuthState>, headers: HeaderMap) -> StatusCode {
    if state.gate() == AuthGate::Sso
        && let Some(token) = extract_token(&headers, None)
    {
        let _ = state.revoke_token(&token).await;
    }
    StatusCode::NO_CONTENT
}

async fn status(State(auth): State<AuthState>) -> Response {
    // No gate means the API is open (loopback development). The pre-SSO
    // contract was 404 here, and the shell infers "no auth" from it; returning
    // 200 with mode=none would make the SPA demand a login on an open instance.
    if auth.gate() == AuthGate::None {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(auth.status_response().await).into_response()
}

/// The caller's own identity. Gateway-agnostic (`secret` → root, `sso` → the
/// session's name/role), and readable by every role, so the shell does not
/// have to infer the profile from an admin-only endpoint.
async fn me(
    State(state): State<AuthState>,
    Extension(user): Extension<UserContext>,
) -> Json<serde_json::Value> {
    // Credential source drives the account menu label: SSO session, the
    // static config secret (`root`), a named personal/automation token, or
    // the open loopback development gate.
    let credential = super::middleware::credential_of(state.gate(), &user);
    Json(json!({
        "token_id": user.token_id,
        "name": user.name,
        "role": user.role,
        "credential": credential,
    }))
}

/// Routes nested under the API router. Status is auth-exempt; login is not.
/// The SSO routes carry their own visibility rules (public flow vs admin).
pub fn auth_routes(state: AuthState) -> Router {
    Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/status", get(status))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/auth/tokens", get(list_tokens).post(create_token))
        .route(
            "/api/v1/auth/tokens/{id}",
            delete(revoke_token).put(update_token),
        )
        .route("/api/v1/auth/tokens/{id}/renew", post(renew_token))
        .route("/api/v1/auth/secret/disable", post(disable_auth_secret))
        .route("/api/v1/audit", get(super::audit_api::list_audit))
        .route("/api/v1/audit/export", get(super::audit_api::export_audit))
        .route("/api/v1/audit/verify", get(super::audit_api::verify_audit))
        .merge(super::sso::routes::sso_routes())
        .with_state(state)
}

// ------------------------------------------------------------------ api tokens

/// Named API tokens (`super token list/create/revoke`, CI credentials).
/// Served identically in OSS and licensed mode.
/// The list is a bare array: the CLI deserializes `Vec<AuthTokenInfo>`.
async fn list_tokens(State(state): State<AuthState>) -> Response {
    let Some(sso) = state.sso() else {
        return not_found();
    };
    match sso.store().list_api_tokens().await {
        // Superset of AuthTokenInfo (adds last_used_at for the dashboard);
        // the CLI deserializes the contract fields and ignores the rest.
        Ok(rows) => Json(
            rows.into_iter()
                .map(|row| {
                    json!({
                        "id": row.id,
                        "name": row.name,
                        "token_prefix": row.token_prefix,
                        "role": row.role,
                        "created_at": row.created_at,
                        "last_used_at": row.last_used_at,
                        "expires_at": row.expires_at,
                        "purpose": row.purpose,
                    })
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => {
            tracing::error!(error = %e, "cannot list api tokens");
            server_error()
        }
    }
}

#[derive(Debug, Deserialize)]
struct CreateTokenBody {
    name: String,
    role: common::UserRole,
    /// Unix seconds; absent = never expires.
    #[serde(default)]
    expires_at: Option<u64>,
    /// `personal` (local sign-in credential when SSO is off) or `automation`.
    /// Absent = `automation` (CLI / CI compatibility).
    #[serde(default)]
    purpose: Option<String>,
}

async fn create_token(
    State(state): State<AuthState>,
    Extension(user): Extension<UserContext>,
    Json(body): Json<CreateTokenBody>,
) -> Response {
    let Some(sso) = state.sso() else {
        return not_found();
    };
    let name = body.name.trim();
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' || c == '@')
    {
        return bad_request(
            "token name must be 1-64 characters of letters, digits, '.', '_', '-' or '@'",
        );
    }

    let purpose = match body.purpose.as_deref() {
        None | Some("automation") => "automation",
        Some("personal") => "personal",
        Some(_) => return bad_request("purpose must be 'personal' or 'automation'"),
    };

    let expires_at = match body.expires_at {
        Some(expires_at) if expires_at <= now_secs() => {
            return bad_request("expires_at must be in the future");
        }
        other => other,
    };

    let token = format!("su_{}", super::sso::pkce::random_token());
    let token_sha256 = super::sso::pkce::token_hash(&token);
    // Display prefix: first 10 chars of the plaintext + ellipsis (buz-style);
    // enough to tell tokens apart, useless for authentication.
    let token_prefix = format!("{}…", token.chars().take(10).collect::<String>());
    let id = uuid::Uuid::new_v4().simple().to_string();
    let role = match body.role {
        common::UserRole::Admin => "admin",
        common::UserRole::Operator => "operator",
        common::UserRole::Viewer => "viewer",
    };

    if let Err(e) = sso
        .store()
        .insert_api_token(NewApiToken {
            id: &id,
            token_sha256: &token_sha256,
            token_prefix: &token_prefix,
            name,
            role,
            created_by: &user.name,
            created_at: now_secs(),
            expires_at,
            purpose,
        })
        .await
    {
        if format!("{e:#}").contains("UNIQUE") {
            return bad_request("a live personal token with that name already exists");
        }
        tracing::error!(error = %e, "cannot create api token");
        return server_error();
    }
    let _ = sso
        .store()
        .audit(AuditEvent {
            kind: "token_created",
            sub: None,
            email: None,
            ip: None,
            ua: None,
            detail: Some(&format!(
                "{name} ({role}, {purpose}) created by {}",
                user.name
            )),
        })
        .await;

    (
        StatusCode::CREATED,
        Json(common::CreateTokenResponse {
            token,
            record: common::AuthTokenInfo {
                id,
                name: name.to_string(),
                token_prefix,
                role: body.role,
                created_at: now_secs(),
                last_used_at: None,
                expires_at,
                purpose: purpose.to_string(),
            },
        }),
    )
        .into_response()
}

async fn revoke_token(
    State(state): State<AuthState>,
    Extension(user): Extension<UserContext>,
    Path(id): Path<String>,
) -> Response {
    let Some(sso) = state.sso() else {
        return not_found();
    };
    match sso.store().revoke_api_token(&id).await {
        Ok(revoked) => {
            if revoked {
                let _ = sso
                    .store()
                    .audit(AuditEvent {
                        kind: "token_revoked",
                        sub: None,
                        email: None,
                        ip: None,
                        ua: None,
                        detail: Some(&format!("{id} revoked by {}", user.name)),
                    })
                    .await;
            }
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "cannot revoke api token");
            server_error()
        }
    }
}

/// Rotate a token's secret in place: same id/name/role/expiry, the old secret
/// stops working immediately. Admins may renew any token; other roles only
/// their own (`token_id` is the token row id for API-token sessions).
async fn renew_token(
    State(state): State<AuthState>,
    Extension(user): Extension<UserContext>,
    Path(id): Path<String>,
) -> Response {
    let Some(sso) = state.sso() else {
        return not_found();
    };
    if id.is_empty() {
        return bad_request("missing token id");
    }
    if !user.role.is_admin() && user.token_id != id {
        return forbidden("can only renew your own token");
    }
    let token = format!("su_{}", super::sso::pkce::random_token());
    let token_sha256 = super::sso::pkce::token_hash(&token);
    let token_prefix = format!("{}…", token.chars().take(10).collect::<String>());
    let now = now_secs();
    match sso
        .store()
        .renew_api_token(&id, &token_sha256, &token_prefix, now)
        .await
    {
        Ok(Some(row)) => {
            let _ = sso
                .store()
                .audit(AuditEvent {
                    kind: "token_renewed",
                    sub: None,
                    email: None,
                    ip: None,
                    ua: None,
                    detail: Some(&format!("{id} renewed by {}", user.name)),
                })
                .await;
            let role = match row.role.as_str() {
                "admin" => common::UserRole::Admin,
                "operator" => common::UserRole::Operator,
                _ => common::UserRole::Viewer,
            };
            (
                StatusCode::OK,
                Json(common::CreateTokenResponse {
                    token,
                    record: common::AuthTokenInfo {
                        id: row.id,
                        name: row.name,
                        token_prefix: row.token_prefix,
                        role,
                        created_at: row.created_at,
                        last_used_at: row.last_used_at,
                        expires_at: row.expires_at,
                        purpose: row.purpose,
                    },
                }),
            )
                .into_response()
        }
        Ok(None) => not_found(),
        Err(e) => {
            tracing::error!(error = %e, "cannot renew api token");
            server_error()
        }
    }
}

#[derive(Debug, Deserialize)]
struct UpdateTokenBody {
    role: common::UserRole,
}

/// `PUT /api/v1/auth/tokens/{id}` — change a live token's role in place.
/// Admin only (the `/auth/tokens` prefix is Admin in the RBAC policy). The
/// secret, name, purpose and expiry are untouched, so no re-distribution is
/// needed; the new role applies to the very next request.
async fn update_token(
    State(state): State<AuthState>,
    Extension(user): Extension<UserContext>,
    Path(id): Path<String>,
    Json(body): Json<UpdateTokenBody>,
) -> Response {
    let Some(sso) = state.sso() else {
        return not_found();
    };
    if id.is_empty() {
        return bad_request("missing token id");
    }
    let role = match body.role {
        common::UserRole::Admin => "admin",
        common::UserRole::Operator => "operator",
        common::UserRole::Viewer => "viewer",
    };
    match sso.store().update_api_token_role(&id, role).await {
        Ok(Some(row)) => {
            let _ = sso
                .store()
                .audit(AuditEvent {
                    kind: "token_role_changed",
                    sub: None,
                    email: None,
                    ip: None,
                    ua: None,
                    detail: Some(&format!(
                        "{} ({}) role -> {role} by {}",
                        row.name, row.id, user.name
                    )),
                })
                .await;
            Json(json!({ "ok": true, "role": role })).into_response()
        }
        Ok(None) => not_found(),
        Err(e) => {
            tracing::error!(error = %e, "cannot update api token role");
            server_error()
        }
    }
}

/// `POST /api/v1/auth/secret/disable` — retire config `auth_secret` login once
/// at least one active Admin API token exists. Auto re-enabled when no active
/// Admin token remains (see `AuthState::secret_login_allowed`).
async fn disable_auth_secret(
    State(state): State<AuthState>,
    Extension(user): Extension<UserContext>,
) -> Response {
    let Some(sso) = state.sso() else {
        return not_found();
    };
    if !user.role.is_admin() {
        return forbidden("admin role required");
    }
    if !sso.store().has_active_admin_token().await.unwrap_or(false) {
        return bad_request("create at least one Admin Access Token before disabling auth_secret");
    }
    if let Err(e) = sso.store().set_auth_secret_disabled(true).await {
        tracing::error!(error = %e, "cannot disable auth_secret");
        return server_error();
    }
    let _ = sso
        .store()
        .audit(AuditEvent {
            kind: "auth_secret_disabled",
            sub: None,
            email: None,
            ip: None,
            ua: None,
            detail: Some(&format!("disabled by {}", user.name)),
        })
        .await;
    (StatusCode::OK, Json(json!({ "status": "ok" }))).into_response()
}
