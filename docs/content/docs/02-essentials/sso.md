---
title: "SSO (OIDC)"
weight: 4
description: "Sign in to the dashboard and CLI with Signet (OIDC) — Authorization Code + PKCE, local sessions, role mapping. Signet is the only officially supported provider."
aliases:
  - /docs/02-essentials/sso/
---

**On this page:** [How it works](#how-it-works) → [Setup](#setup) → [Role mapping](#role-mapping) → [CLI sign-in](#cli-sign-in) → [Sign-out](#sign-out) → [Break-glass](#break-glass) → [FAQ](#faq).

`superd` supports **Signet OIDC** sign-in for the dashboard and CLI: point it at **[Signet](https://github.com/schiplat/signet)**, our identity management platform (Authorization Code + PKCE, confidential client), map people to the existing `viewer` / `operator` / `admin` roles, and stop sharing the static `auth_secret`. Signet is the **only officially supported IdP** — other providers are outside the support scope and test matrix, and no compatibility is promised.

> **Supported provider: Signet.** superd's OIDC integration is verified end-to-end against Signet — discovery, PKCE S256, RP-initiated logout, and back-channel logout are all exercised in our test matrix, so the setup below is known-good with it. Use **Test connection** to confirm discovery and JWKS before enabling.

## How it works

Exactly one gate guards the API at any time, with a fixed precedence:

```
SSO (OIDC)  >  auth_secret  >  none (loopback only)
```

- Enabling SSO switches the gate **off** the static `auth_secret` — the secret stays in `conf/super.toml` but is dormant (it is the break-glass fallback, see below). Named API tokens are dormant too: while SSO is the gate, only SSO sessions authenticate; revoking every session or disabling SSO returns the instance to the `auth_secret` gate.
- Sign-in is the OIDC **Authorization Code + PKCE (S256)** flow with a confidential client. superd verifies the ID token (issuer, audience, nonce, expiry, signature via the provider's JWKS) and issues a local session token (`su_…`, stored hashed).
- Sessions live in a local, owner-only SQLite store (`data/auth.db`). The browser holds an HttpOnly exchange cookie for one call, then keeps the session token like any other credential.
- Roles are **re-evaluated on every request** from your ordered rules — removing someone at the IdP takes effect immediately, and rule changes apply without re-issuing sessions.

SSO is part of the core auth gate in every edition — a licensed install uses the same SSO settings, sessions, and tokens as OSS.

## Setup

Everything is configured in the dashboard: **Settings → SSO** (admin role required). No config-file changes, no restart.

> **Need a Signet server?** Run the official Docker image [`schiplat/signet`](https://hub.docker.com/r/schiplat/signet) next to a PostgreSQL:
>
> ```bash
> docker network create signet-net
> docker run -d --restart unless-stopped --name signet-db --network signet-net \
>   -e POSTGRES_USER=signet -e POSTGRES_PASSWORD=signet -e POSTGRES_DB=signet \
>   postgres:16-alpine
> docker run -d --restart unless-stopped --name signet --network signet-net -p 8443:8443 \
>   -e SIGNET_DATABASE_URL=postgres://signet:signet@signet-db:5432/signet \
>   -v signet_data:/app/data \
>   schiplat/signet:latest
> ```
>
> Open `http://localhost:8443` — the first visit redirects to `/setup` to create the administrator account (email, display name, password) and sign in. More in the [Signet README](https://github.com/schiplat/signet#quick-start).

1. **Set Signet's issuer** — Signet → **Settings → Server identity → Issuer**: the origin clients use to reach Signet (`http://localhost:8443` for the Docker quick start, `https://sso.example.com` in production) → **Save**. It must match superd's *Issuer URL* exactly.
2. **Fill the superd form first** — set **Public base URL** (super's origin only) so the page derives the three registration URIs:
   - **Callback** — `https://<your-superd-host>/api/v1/auth/oidc/callback` (missing → sign-in fails)
   - **Back-channel logout** — `https://<your-superd-host>/api/v1/auth/oidc/backchannel-logout` (missing → an IdP-side disable waits for the session's natural expiry instead of revoking immediately)
   - **Post-logout landing** — `https://<your-superd-host>/login?signedout=1` (missing → the browser stays on the provider page after sign-out)
3. **Register the client in Signet** — Signet → **Applications → Register Client** (expand **Advanced options** for the logout URIs, scopes, and IP restriction):
   - **Client ID**: `super`
   - **Redirect URIs**: paste **Callback**
   - **Post-logout Redirect URIs**: paste **Post-logout landing**
   - **Back-channel logout URI**: paste **Back-channel logout**
   - **Scopes**: `openid`, `profile`, `email`, `groups` (one per line) — must cover superd's *Scopes* (Signet's default is `openid profile email`; add `groups` on both sides for group-based role rules)
   - **Restrict by source IP**: off by default — leave it off, or allowlist superd's egress IP/CIDR (when Signet runs in Docker, superd's calls arrive from the Docker bridge gateway, e.g. `172.17.0.1` or your custom network's gateway)
   - Click **Register**, then copy the **Client secret** from the dialog — it is shown only once.
4. **Connect superd** — paste **Issuer URL**, **Client ID**, and **Client secret** (the dashboard's **Use Signet preset** fills the Signet defaults: scopes `openid profile email groups`, groups claim `groups`, token endpoint auth `client_secret_basic`). For the local `http://localhost:8443` Docker setup, also switch on **Allow plain-http issuer** (loopback only). The secret is write-only: it is kept in the local auth store and never returned by the API.
5. **Add role rules** — first match wins, no match rejects the sign-in. Selectors are combined with AND; `groups_any` matches any listed group (OR), and `email` only matches a verified address:
   ```json
   [
     { "match": { "groups_any": ["super-admins"] },  "role": "admin" },
     { "match": { "sub": "usr_01J9EXAMPLE" },        "role": "admin" },
     { "match": { "email": "ops@example.com" },      "role": "operator" },
     { "match": { "groups_any": ["team-viewers"] },  "role": "viewer" }
   ]
   ```
   `sub` is the stable identity — prefer it for grants. `groups_any` needs the `groups` scope on both sides (superd *Scopes* and the Signet client's *Scopes*); Signet emits the `groups` claim only when that scope is requested. Up to 200 ordered rules are accepted; a rule with no selectors never matches.
6. **Session policy** — set the absolute session lifetime (default 12 hours, 5 minutes–30 days) and idle timeout (default 60 minutes, 5 minutes–7 days, never exceeding the lifetime) in the same settings form.
7. **Test connection → Save & apply** — **Test connection** validates discovery + JWKS and reports issuer match, the token endpoint, whether the provider supports RP-initiated logout (end-session), and the negotiated client auth. **Save & apply** with *Sign-in enabled* flips the gate immediately; the next dashboard visit shows *Sign in with Signet*. From then on the page keeps a live health note: if a sign-in attempt or test cannot reach the provider while SSO is enabled, a warning banner shows when it last failed and why — so a dark-green switch with a dead provider is never the only signal.

> **Signet setup gotchas:** the client's **Restrict by source IP** is off by default — if you turn it on, allow superd's egress IP (with Signet in Docker that is the Docker bridge gateway) or authorize/token calls are rejected. superd's *Scopes* must be a subset of the client's allowed scopes (`openid profile email`, plus `groups` for group rules; the Signet preset requests all four), the redirect URIs must match exactly, and PKCE S256 is enforced automatically. Signet's Docker default issuer is `http://localhost:8443` — that needs **Allow plain-http issuer** and must be saved in Signet under Settings → Server identity first.

The CLI can do the same without the dashboard:

```bash
printf '%s' "$OIDC_CLIENT_SECRET" | super --server http://… auth sso secret
super --server http://… auth sso enable \
  --issuer https://sso.example.com --client-id super \
  --base-url https://super.example.com \
  --role-rule groups=super-admins:admin
super --server http://… auth sso test      # discovery + JWKS check
super --server http://… auth sso status
super --server http://… auth sso disable   # revoke all SSO sessions, fall back to auth_secret
```

- `--secret-stdin` on `enable` stores the secret and enables SSO in one command: `printf '%s' "$OIDC_CLIENT_SECRET" | super auth sso enable … --secret-stdin`.
- Using a `groups=` role rule automatically adds the `groups` scope when it is missing (Signet only emits the `groups` claim when that scope is requested) — make sure the Signet client's allowed scopes include `groups` too. The other fields (`groups_claim`, `token_auth_method`, `allow_insecure_issuer`) keep their Signet-friendly defaults (`groups`, `client_secret_basic`, off).
- For the local Docker Signet (`http://localhost:8443`), add `--allow-insecure --issuer http://localhost:8443`.

## Role mapping

| Fact | Source |
| :--- | :--- |
| Who you are | the IdP: immutable `sub`, email, groups |
| What you may do | **local rules only** — the first matching rule assigns `viewer` / `operator` / `admin` |

Rules are re-evaluated on every request; **default deny** (an unmapped account cannot sign in). A rule whose claim is absent does not match — an email rule never grants an unverified address.

Denied sign-ins are not silent: the settings page lists the identities the rules rejected over the last 7 days (identity, attempt count, the reason of the last attempt — *no rule matched* vs. *email not verified*), so a missing or too-strict rule is a one-glance fix. There is no per-person approval — access is granted by adding or repairing a rule.

## CLI sign-in

Once SSO is the gate, `super login <secret>` no longer applies. Use the device-code flow instead:

```bash
super login --sso
# Non-default server: super login --sso --url https://super.example.com
# Approve this sign-in from a signed-in browser:
#   https://super.example.com/auth/cli?code=XXXX-XXXX
# Confirm code XXXX-XXXX to finish.
# Waiting for approval…
# Signed in via SSO as Ops (admin). Credentials saved to ~/.super/cli.json
```

`super auth sso status` prints the stored provider settings (issuer, public URL, scopes, groups claim, token auth, role-rule count); `super auth sso test` reports issuer match, endpoints, end-session support, and client auth.

The CLI session inherits the approving user's role and is revoked by the same controls as any browser session (session list, logout, disable).

## Sign-out

Sign-out works in both directions, so access ends when *you* leave or when the IdP says so:

| Direction | Mechanism | Effect |
| :--- | :--- | :--- |
| You click **Sign out** | RP-initiated logout (`GET /api/v1/auth/oidc/logout`) | The local session is revoked immediately; when the provider advertises an `end_session_endpoint`, the browser is sent there with the last sign-in's ID token as the hint, so the **provider session ends too** — the provider then fires its back-channel logout and returns the browser to the login page. |
| The IdP disables or signs out the user | Back-channel logout (`POST /api/v1/auth/oidc/backchannel-logout`) | The provider posts a signed logout token; superd verifies it (signature, issuer, audience, event member, freshness) and **revokes all of that identity's sessions immediately**. Registered providers only — without the back-channel URI, an IdP-side disable takes effect at the session's natural expiry. |

Administrators can additionally revoke any or all sessions from the settings page; revocation is always immediate. If the provider does not support RP-initiated logout, Sign out still clears the local session and lands on the login page.

## Break-glass

| Scenario | Path |
| :--- | :--- |
| IdP outage | Existing sessions keep working until their TTL; new sign-ins fail until the IdP returns, and the settings page shows a warning banner once an attempt has failed. |
| SSO misconfigured / store unreadable | The dashboard falls back to a configured `auth_secret` at startup; without one, superd **refuses to start** (fail-closed) rather than serving an unauthenticated API. |
| Locked out entirely | Move `data/auth.db` aside and restart — superd falls back to `auth_secret`. There is no backdoor. |

Keep `auth_secret` set while SSO is enabled (it is dormant, but it is the recovery path). `super doctor` reports when the break-glass credential is missing.

## FAQ

**Which provider should I use?** Signet — it is the only officially supported provider, and superd's SSO integration is verified and adapted against it end-to-end (configuration, sign-in, and sign-out are covered by our test matrix). Other IdPs are not supported and are not covered by compatibility guarantees.

**Are users stored locally?** No accounts are created. Sessions reference IdP identities; roles come from your rules.

**How fast does an IdP-side disable take effect?** With the back-channel logout URI registered: immediately (roles are also re-evaluated per request, so a demoted but still-valid session loses its rights at once). Without it: at the session's natural expiry (12 h absolute / 60 min idle by default, or until an admin revokes the session).

**What happens on downgrade to a pre-SSO release?** The old superd ignores `data/auth.db` and falls back to `auth_secret` (or refuses to start on a non-loopback bind). Keep `auth_secret` configured while you evaluate SSO.

**Is the client secret safe at rest?** It is stored in the owner-only local auth store next to your sessions, never returned by any API, and rotation keeps the previous value valid for a 15-minute window. Anyone who can read that file can already read `conf/super.toml` — same trust tier, no secrets in the dashboard.
