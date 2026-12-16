//! Auth API DTOs for optional `security` plugin routes (`/api/v1/auth/…`).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::auth_sso::{AuthMode, SsoStatus};

/// Auth role
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Viewer,
    Operator,
    Admin,
}

impl UserRole {
    pub fn is_admin(&self) -> bool {
        matches!(self, Self::Admin)
    }
}

/// Persisted auth token record (includes hash; never send hash to clients).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthRecord {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    pub token_prefix: String,
    pub role: UserRole,
    pub created_at: u64,
    /// Unix seconds of the last authenticated use; `None` = never used.
    #[serde(default)]
    pub last_used_at: Option<u64>,
    /// Unix seconds; `None` = never expires. Expired tokens never authenticate.
    #[serde(default)]
    pub expires_at: Option<u64>,
}

/// Public token metadata (safe for API responses). The optional fields are
/// `serde(default)` so an older peer (OSS CLI, older dashboard) can consume a
/// richer list and vice versa — the contract fields stay first.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct AuthTokenInfo {
    pub id: String,
    pub name: String,
    pub token_prefix: String,
    pub role: UserRole,
    pub created_at: u64,
    #[serde(default)]
    pub last_used_at: Option<u64>,
    #[serde(default)]
    pub expires_at: Option<u64>,
    /// `personal` (local sign-in credential when SSO is off) or `automation`
    /// (CLI / CI). Defaults to `automation` for older peers.
    #[serde(default = "default_token_purpose")]
    pub purpose: String,
}

fn default_token_purpose() -> String {
    "automation".to_string()
}

impl From<&AuthRecord> for AuthTokenInfo {
    fn from(r: &AuthRecord) -> Self {
        Self {
            id: r.id.clone(),
            name: r.name.clone(),
            token_prefix: r.token_prefix.clone(),
            role: r.role.clone(),
            created_at: r.created_at,
            last_used_at: r.last_used_at,
            expires_at: r.expires_at,
            purpose: default_token_purpose(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct CreateTokenRequest {
    pub name: String,
    pub role: UserRole,
    /// Unix seconds; absent = never expires.
    #[serde(default)]
    pub expires_at: Option<u64>,
    /// `personal` or `automation`; absent = `automation`.
    #[serde(default)]
    pub purpose: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CreateTokenResponse {
    pub token: String,
    pub record: AuthTokenInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserContext {
    pub token_id: String,
    pub name: String,
    pub role: UserRole,
}

/// `GET /api/v1/auth/status` payload.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthStatusResponse {
    /// True when an Admin has explicitly disabled config `auth_secret`.
    pub auth_secret_disabled: bool,
    /// At least one Admin Access Token exists.
    pub has_admin_token: bool,
    /// Caller may call `POST /api/v1/auth/secret/disable`.
    pub can_disable_auth_secret: bool,
    /// Whether Bearer `auth_secret` is accepted right now.
    pub auth_secret_login_allowed: bool,
    /// True when token CRUD (`/auth/tokens`) is available (the auth store is
    /// open). Which gate is active is `mode`, never this flag.
    #[serde(default)]
    pub token_management: bool,
    /// Where the effective `[server].auth_secret` came from (`config`,
    /// `generated`, `placeholder`) — display-only, so the settings page can
    /// say where the break-glass credential lives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_source: Option<String>,
    /// The gate that actually guards the API right now.
    #[serde(default)]
    pub mode: AuthMode,
    /// SSO facts for the login page and the settings entry; `None` when the
    /// auth store is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sso: Option<SsoStatus>,
}
