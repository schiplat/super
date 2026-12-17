---
title: "Authentication"
weight: 3
description: "Built-in authentication for every superd: admin secret, named API tokens (su_…), Signet OIDC SSO, and the operation audit log."
aliases:
  - /docs/05-advanced-management/authentication/
  - /docs/05-advanced-management/authentication
---

**On this page:** [Can OSS use `--token`?](#can-oss-use---token) → [Credentials](#credentials) → [Admin secret](#admin-secret) → [API tokens](#api-tokens) → [Transport security (TLS)](#transport-security-tls) → [Licensed deployments](#licensed-deployments) → [Managing tokens (HTTP API)](#managing-tokens-http-api) → [Roles](#roles). For signing in with Signet (the officially supported OIDC provider), see [SSO (OIDC)](/docs/02-essentials/sso/). Role details and the operation audit log live under [Advanced Management](/docs/05-advanced-management/).

Authentication is a **single built-in implementation in `superd`** — the same gate serves OSS and licensed installs. Licensed plugins no longer take over the auth gate: they only add capabilities (`notify`, `isolation`).

## Can OSS use `--token`?

**Yes.** When you set a non-empty **`auth_secret`** in `conf/super.toml`, that string **is** the Bearer credential for:

- `super --token <secret> …`
- `export SUPER_TOKEN=<secret>`
- `super login <secret>`
- Dashboard login
- `Authorization: Bearer <secret>`

```bash
super --token 'your-auth-secret' list
```

`--token` only means “send this string as Bearer”. superd additionally has **named API tokens** (`su_…`, see [API tokens](#api-tokens)) and [OIDC SSO](/docs/02-essentials/sso/) sessions.

> **Tip:** a secret passed as a CLI flag is visible in the local process list (`ps`) while the command runs. For interactive shells prefer `super login <secret>` (saved to `~/.super/cli.json`, mode `0600`) or `export SUPER_TOKEN=…`; keep `--token` for scripts that source the value from a protected store.

## Credentials

| Credential | Availability | Notes |
| :--- | :--- | :--- |
| `auth_secret` (`[server]` in `conf/super.toml`) | ✅ Every edition | Single shared secret; bootstrap Admin Bearer and break-glass credential |
| Named API tokens (`su_…`, per-token role) | ✅ Every edition | SHA-256-only storage in `data/auth.db`; expiry, renew, revoke |
| [Signet OIDC SSO](/docs/02-essentials/sso/) — the only officially supported IdP | ✅ Every edition | Sessions + role rules in `data/auth.db` |
| `notify` / `isolation` plugins | 💎 Subscription | Add webhook notifications and cgroup limits — they do **not** change how you authenticate |

---

## Admin secret

### Rules

| Situation | Behavior |
| :--- | :--- |
| Default (`host = "127.0.0.1"`, no `auth_secret`) | API **open** (local CLI / scripts) |
| Non-empty `auth_secret` | **Auth on** — Bearer = that value |
| Non-loopback TCP **without any auth gate** (`auth_secret` or OIDC SSO) | **Refuse to start** |
| Non-loopback TCP with a shipped **placeholder** (`CHANGE-ME-…`) | Placeholder never authenticates — superd generates a random **ephemeral secret**, persists it at `data/auth_secret.generated` (mode 0600, stable across restarts) and prints it to the log |
| Placeholder on loopback / socket-only | Auth on with the placeholder (local exposure only); startup warning |
| Unix socket only (`socket_only`) | Open (filesystem ACLs); set `auth_secret` if you want Bearer auth anyway |

Set a real `auth_secret` for a stable credential; the generated ephemeral secret is meant for out-of-the-box starts (Docker, first run) where no secret was provisioned. Delete `data/auth_secret.generated` to force a new one.

There is **no** on-disk `auth.key`. The only static secret is `auth_secret` in config. Because the file holds a live credential, keep it owner-readable only:

```bash
chmod 600 conf/super.toml
```

`superd` warns at startup if `auth_secret` is set and the config is group/world-readable.

```toml
# conf/super.toml — enable auth (also required for non-loopback binds)
[server]
auth_secret = "your-own-long-random-string"
host = "127.0.0.1"   # default; use 0.0.0.0 only with auth_secret set
```

### Use the secret

```bash
SECRET='your-own-long-random-string'   # same as auth_secret in toml

super login "$SECRET"
super list

super --token "$SECRET" list
export SUPER_TOKEN="$SECRET"

curl -H "Authorization: Bearer $SECRET" \
  http://127.0.0.1:9002/api/v1/programs
```

Dashboard: open `/`, paste the same string when prompted.

## API tokens

Named, revocable credentials for the dashboard, CLI, and automation. Each token authenticates **with its own role** — so a viewer token cannot mutate anything. With SSO off, a **personal** token is a person's dashboard login credential; **automation** tokens are for the CLI and CI. With SSO enabled, only SSO sessions authenticate — tokens stay stored but dormant, like the static secret.

```bash
super --token "$SECRET" token create ci --role operator             # plaintext shown once
super --token "$SECRET" token create ci --role operator --expires 30 # expires in 30 days
super --token "$SECRET" token list
super --token "$SECRET" token revoke <id>
super --token "$OP_TOKEN" list                                       # the token is a Bearer credential
```

| Fact | Behavior |
| :--- | :--- |
| Storage | Only the SHA-256 hash, in the owner-only `data/auth.db` (next to SSO sessions and settings) |
| Roles | `viewer` (read-only) · `operator` (read + manage programs) · `admin` (everything, incl. tokens) |
| Purpose | `personal` — one person's sign-in credential at the dashboard login page when SSO is off; name must be unique among live personal tokens; dashboard default is a 90-day expiry. `automation` — CLI/CI credential, default no expiry. CLI/API creation defaults to `automation` when `purpose` is omitted |
| Expiry | Optional custom date (dashboard; **personal tokens default to 90 days**, automation tokens default to no expiry) or `--expires <days>` (CLI); expired tokens stop authenticating immediately but stay listed with an `expired` badge |
| Renewal | Dashboard **Renew** or `POST /api/v1/auth/tokens/{id}/renew` — same id/name/role, old secret invalidated immediately; non-admins may renew only their own token (the API Tokens page and token list are Admin-only) |
| Role change | Dashboard **Role** or `PUT /api/v1/auth/tokens/{id}` with `{"role":"viewer\|operator\|admin"}` — Admin only; applies to the very next request, secret/name/purpose/expiry unchanged, audited as `auth.token_role_changed` (and raised as a security alert) |
| Revocation | Immediate; `last_used` is tracked per token |
| Gate | Lives under the static-secret gate — dormant once [SSO](/docs/02-essentials/sso/) owns the gate, exactly like the secret itself |
| REST | `GET/POST /api/v1/auth/tokens`, `PUT/DELETE /api/v1/auth/tokens/{id}`, `POST /api/v1/auth/tokens/{id}/renew`, `POST /api/v1/auth/secret/disable` (Admin; the list is a bare array; create accepts `purpose` and `expires_at` unix seconds) |
| Dashboard | Settings → **API Tokens** (Admin only; choose personal/automation, personal defaults to a 90-day expiry, automation to no expiry; one-time reveal, Role, Renew, Revoke) |

## Transport security (TLS)

The API serves **plain HTTP** — `superd` does not terminate TLS itself. Bearer tokens are only as private as the transport, so:

| Deployment | Guidance |
| :--- | :--- |
| Loopback only (`127.0.0.1` / Unix socket) | No TLS needed — traffic never leaves the machine. |
| LAN / non-loopback bind | Front `superd` with a TLS-terminating reverse proxy (nginx, Caddy, Traefik) and keep the direct port firewalled. |
| Exposed via tunnel / public | Always TLS; never expose port 9002 directly. |

```nginx
# nginx snippet — terminate TLS, proxy to a loopback-bound superd
server {
    listen 443 ssl;
    server_name super.example.com;
    location / {
        proxy_pass http://127.0.0.1:9002;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;      # WebSocket (/ws)
        proxy_set_header Connection "upgrade";
        proxy_set_header X-Real-IP $remote_addr;
        proxy_read_timeout 3600s;                    # live log streaming
    }
}
```

Notes:

- Failed authentication attempts are throttled per peer IP: `[server].auth_max_failures` (default `20`) failures within `auth_failure_window` seconds (default `60`) lock that IP out for the rest of the window (`0` disables). Behind a proxy all requests share the proxy's IP — size the limits with that in mind.
- The WebSocket endpoint (`/ws`) is the **only** route that accepts `?token=`; REST endpoints reject query-string tokens outright — send `Authorization: Bearer …` instead. Tokens placed in URLs must be percent-encoded (the bundled Dashboard and `super logs --follow` do this), so secrets containing `&`, `+`, `%`, or `/` survive the trip. Proxies commonly log query strings, so treat proxy logs as sensitive.
- Every authenticated API mutation (non-GET), sensitive read, authentication failure/denial, and auth lifecycle event is written to the **operation audit stream** `logs/audit.jsonl` (with a legacy `logs/audit.log` mirror) by `superd` itself — see [Operation Audit](/docs/05-advanced-management/operation-audit/).

---

## Licensed deployments

A valid `[license].key` **does not change authentication**: the same core gate (`SSO > auth_secret > none`) is used, and your `auth_secret`, named `su_…` tokens, and OIDC SSO keep working exactly as in OSS. What a license adds is the set of authorized **plugins** in `$SUPER_ROOT/plugins/` — currently `notify` (webhook notifications) and `isolation` (cgroup limits, Linux) — gated by the license `claims.grants`.

| Signal | Behavior |
| :--- | :--- |
| Valid license | Authorized plugins load from `$SUPER_ROOT/plugins/`; API auth stays the core gate |
| Retired grants (`security`, `ui`) in an older license | Treated as **no-ops** — no warning, no file required, startup is not blocked |
| Missing plugin file for a granted plugin | Warning in the log and `super check`; the rest of the daemon runs |
| `[license].key` set but invalid (bad signature, expired with `retain_grants_after_expiry = false`, or superd version outside the signed range) | Not treated as licensed — see below |

### Invalid or incompatible license key

If `[license].key` is set but verification fails, `superd` does **not** treat the deployment as licensed:

| Signal | Behavior |
| :--- | :--- |
| Dev-style OSS (loopback, no plugins, no `auth_secret`) | **Degrade** — run OSS without plugins; stderr banner + `super check` / `super doctor` warnings |
| Licensed intent (plugins under `plugins/`, `auth_secret` set, or non-loopback bind) | **Refuse startup** — avoids silent loss of licensed features |
| `[license].strict = true` or `SUPER_LICENSE_STRICT=1` | **Refuse startup** always |

The `SUPER_LICENSE` / `SUPER_LICENSE_STRICT` env overrides are documented in [Environment Variables](/docs/06-internals/environment-variables#license-licensed-deployments).

Production subscription templates ship with `strict = true`. Fix the key, renew, or remove licensed-only configuration to run in OSS mode.

| Mode | API auth | Startup |
| :--- | :--- | :--- |
| OSS (loopback, no `auth_secret`) | Open | OK |
| OSS (`auth_secret` set) | Core Bearer = `auth_secret` | OK |
| OSS (non-loopback, no auth gate: no secret, no SSO) | — | **Refuse start** |
| **Licensed** (valid key) | Same core gate (`auth_secret` / `su_…` tokens / SSO) | OK — loads authorized plugins |
| **Invalid key + licensed intent / strict** | — | **Hard fail** (no OSS fallback) |

#### Troubleshooting license verification

When startup, `super check`, or `super doctor` reports a bad or incompatible license, try these steps locally (no daemon required for `check`):

1. **`super check`** — re-validates `conf/super.toml`, including the license string and plugin grants.
2. **`super doctor`** — runs the same config check, then probes a running daemon; prints the **root key** id this build trusts.

Typical messages and what to do:

| Symptom | Likely cause | What to try |
| :--- | :--- | :--- |
| Missing signing-key certificate | License was truncated or predates the current format | Ask your vendor to **re-issue** the license |
| Certificate not valid for this product | License belongs to a different product | Use the license issued for Super Pro |
| Signing-key certificate expired | The vendor's signing key passed its validity window | Ask your vendor to **re-issue** the license |
| Signature mismatch | Wrong, truncated, or tampered key string | Restore the exact key from your vendor portal; avoid editing `[license].key` |
| Expired or version out of range | Policy or Super version span | Renew or upgrade per your subscription terms — see [Get Super Pro](/go/pro/) |

## Bootstrap with `auth_secret`

Sign in with config `auth_secret` (Dashboard or `super login`), then create API tokens. Creating a token does **not** end the current root session:

```bash
curl -X POST http://127.0.0.1:9002/api/v1/auth/tokens \
  -H "Authorization: Bearer my-super-secure-root-password" \
  -H "Content-Type: application/json" \
  -d '{"name":"ci-bot","role":"operator"}'
```

By default **`auth_secret` stays usable** even after tokens exist (with a Dashboard warning). Prefer generated `su_…` tokens for day-to-day access.

### Optional: disable `auth_secret`

An **Admin** (including a root session still using `auth_secret`) can explicitly disable config `auth_secret` after **at least one Admin token** exists:

- Dashboard → Settings → API Tokens → **Disable auth_secret**
- Or `POST /api/v1/auth/secret/disable`

State is persisted in the `auth_settings` table of `$SUPER_ROOT/data/auth.db`. While disabled, Bearer/`auth_secret` login is rejected.

**Recovery:** revoke **all Admin** tokens — `auth_secret` is re-enabled automatically. Startup still reads `auth_secret` from `super.toml` as the configured break-glass credential.

API token records, SSO sessions, and `auth_secret_disabled` all live in the owner-only `data/auth.db` (SHA-256 token hashes only). Keep it owner-readable (`chmod 600`) — `super doctor` flags group/world access.

> [!WARNING]
> Without `auth_secret` and without SSO, the loopback API is open and the middleware injects a local root identity — `GET /api/v1/auth/status` intentionally answers **404** so the shell can infer "no auth", but the other `/api/v1/auth/*` routes are still mounted (token management is usable locally). Non-loopback binds with no auth gate still refuse to start. Set `auth_secret` for the admin Bearer and named API tokens (`su_…`), or enable [Signet SSO](/docs/02-essentials/sso/).

## Managing Tokens (HTTP API)

### Login / logout / status

```bash
curl -X POST http://127.0.0.1:9002/api/v1/auth/login \
  -H "Authorization: Bearer <token-or-auth_secret>"

curl -X POST http://127.0.0.1:9002/api/v1/auth/logout \
  -H "Authorization: Bearer <token-or-auth_secret>"

curl -H "Authorization: Bearer <token>" http://127.0.0.1:9002/api/v1/auth/status
curl -H "Authorization: Bearer <token>" http://127.0.0.1:9002/api/v1/auth/me
```

`GET /api/v1/auth/status` is auth-exempt and reports the active gate and available features: `mode` (`none` / `secret` / `sso`), `auth_secret_disabled`, `has_admin_token`, `can_disable_auth_secret`, `auth_secret_login_allowed`, `token_management`, `secret_source` (`config` / `generated` / `placeholder`), and `sso` (`enabled`, `available`, `login_path`).

`GET /api/v1/auth/me` returns the caller's identity: `token_id`, `name`, `role`, and `credential` (`secret` for the static config secret, `token` for a named API token, `sso` for an SSO session, `local` for the open loopback gate). The account menu shows this credential source so an operator can tell which login they are using.

### List Tokens

**Admin only** — the token inventory is part of the Admin-only management plane (Viewer/Operator receive `403`, recorded as `auth.denied`). The response lists metadata only (no secret): `id`, `name`, `token_prefix`, `role`, `created_at`, `last_used_at`, `expires_at`, `purpose`.

```bash
curl -H "Authorization: Bearer <token>" http://127.0.0.1:9002/api/v1/auth/tokens
```

### Renew (rotate) a Token

Same id/name/role; old secret is invalidated immediately. Non-admins may renew only their own token (self-service by token id; the token list itself is Admin-only).

```bash
curl -X POST -H "Authorization: Bearer <token>" \
  http://127.0.0.1:9002/api/v1/auth/tokens/<id>/renew
```

### Change a Token's Role

Admin only. Applies to the very next request; the secret, name, purpose, and expiry stay unchanged. Audited as `auth.token_role_changed` (and raises the corresponding audit alert).

```bash
curl -X PUT -H "Authorization: Bearer <admin-token>" \
  -H "Content-Type: application/json" \
  -d '{"role":"operator"}' \
  http://127.0.0.1:9002/api/v1/auth/tokens/<id>
```

### Revoke a Token

Admin only.

```bash
curl -X DELETE -H "Authorization: Bearer <admin-token>" \
  http://127.0.0.1:9002/api/v1/auth/tokens/<id>
```

## Roles

| Role | Permissions |
|------|-------------|
| **Viewer** | Read-only (list, info, logs, stack/notify with secrets redacted). May renew its own token via API; token listing/management is Admin-only. |
| **Operator** | Create programs; manage notification channels; start/stop/restart/signal; read stack redacted. May renew its own token via API; token listing/management is Admin-only. |
| **Admin** | Full access including token management (create/list/renew/role change/revoke), plaintext config, runtime settings, branding, and disabling `auth_secret`. |
