---
title: "Feature Matrix"
weight: 1
description: "OSS core vs optional licensed plugins."
---

| Feature | OSS | Licensed |
| :--- | :---: | :---: |
| **Core Process Management**<br>Start/stop/restart, `autorestart`, multi-process programs (`numprocs`) | ✅ | ✅ |
| **Dependency Orchestration** | ✅ | ✅ |
| **Atomic OTA Updates** | ✅ | ✅ |
| **Health Checks (TCP/HTTP)** | ✅ | ✅ |
| **Log Rotation & Streaming** | ✅ | ✅ |
| **Prometheus Metrics**<br>Basic scrape in OSS; plugin metrics when licensed | ✅ | ✅ |
| **Historical Logs API** | ✅ | ✅ |
| **System Stats API** | ✅ | ✅ |
| **Event reactions** (`[[event_hooks]]`) | ✅ <br>local scripts **or** webhook POST (`command` or `url`) | ✅ <br>same hooks; optional `notify` alongside |
| **Cron Scheduled Tasks** | ✅ | ✅ |
| **Web Dashboard**<br>Overview, Programs, Program detail (incl. **Hot Reload**), Stacks, Events, Settings (General · SSO · API Tokens · Audit · Branding) — embedded in `superd` | ✅ | ✅ |
| **Web-managed runtime settings**<br>Whitelisted `super.toml` fields (log level, audit retention/alerts, auth throttle, flapping thresholds, event retention, child logging) via **Settings → General** or `GET`/`PUT /api/v1/settings`; `data/settings.json` overrides take precedence and apply live where possible | ✅ | ✅ |
| **API authentication**<br>Admin `auth_secret` + named API tokens (`su_…`, per-token role, expiry, renew) | ✅ | ✅ |
| **SSO (OIDC)**<br>[Signet](https://github.com/schiplat/signet), our identity platform, is the only officially supported provider (Authorization Code + PKCE, end-to-end tested) | ✅ | ✅ |
| **RBAC (User Roles)**<br>Viewer / Operator / Admin for SSO sessions and named tokens | ✅ | ✅ |
| **Authentication audit**<br>SSO sign-in events, denied identities, session list (`data/auth.db`) | ✅ | ✅ |
| **Operation audit stream**<br>Structured hash-chained `logs/audit.jsonl`: API mutations, sensitive reads, auth failures/denials, auth lifecycle, system events; query/export/verify API + CLI + Dashboard page; rotation & retention; `audit_alert` security alerts | ✅ | ✅ |
| **Linux Cgroups Isolation**<br>`isolation` plugin (**Linux only**) | ❌ | ✅ |
| **Alerting**<br>`notify` plugin: IM templates, multi-channel routing, [storm suppression](/docs/05-advanced-management/event-notifications#storm-suppression) | ❌ | ✅ |
| **License** | MIT | Commercial |

Same **`superd`** and **`super`** binaries for both columns — **Licensed** is OSS plus commercial plugins: drop the plugin libraries (`plugins/*.so` on Linux, `*.dylib` on macOS) + `[license].key` in `conf/super.toml` to enable the right-hand column (see [Editions](/docs/07-editions/)). Authentication, RBAC, SSO, and the operation audit log are built into the core in **both** editions — a license never changes the auth gate.

To try, renew, or learn about the commercial plugin set, see **[Get Super Pro](/go/pro/)** (free 90-day trial, optional ¥10/mo OSS sponsorship, license version coverage). Existing subscribers can also sign in to the **[Super Pro Portal](https://platform.ddl.sconts.com/portal/login)**.

> [!IMPORTANT]
> A valid `[license].key` authorizes the commercial plugins under `$SUPER_ROOT/plugins/` — currently **`notify`** and **`isolation`**. Older licenses that also list retired plugin ids (`security`, `ui`) keep working: those grants are treated as no-ops. See [Authentication](/docs/02-essentials/authentication#licensed-deployments).

## Event hooks vs alerting

**OSS has one reaction mechanism:** `[[event_hooks]]` in `super.toml` — use `command` for local scripts or `url` for a basic webhook POST (raw event JSON). There is no separate “webhook notifications” row or config in OSS; webhook POST **is** an event hook.

**Licensed alerting** is the optional **`notify`** plugin (`conf/notify.toml`) — Slack/钉钉/Teams presets, channel routing, cooldown/batch, and inhibition rules. It listens to the *same* events; you can use **both** hooks and `notify` together. When the plugin loads, the dashboard shell reveals its **Notifications** page.

## Which setup do I need?

### OSS

*   Personal projects, homelab, or local development.
*   Embedded Dashboard and built-in auth: `auth_secret`, named API tokens (`su_…`, per-token role), viewer/operator/admin roles, and [Signet OIDC SSO](/docs/02-essentials/sso/) (the only officially supported IdP). Loopback open by default; set `auth_secret` or enable SSO to turn auth on — required for non-loopback binds.
*   Operation audit stream in `logs/audit.jsonl` (query, export, and verify via CLI or Settings → Audit).
*   Trusted private network (VPN/VPC) with firewall in front of the API if you must expose the port.
*   No strict per-process CPU/memory enforcement.

### Licensed

*   **PaaS** or shared hosting with cgroup isolation (`isolation`, **Linux hosts only**).
*   **Production alerting** (`notify` plugin) — IM/webhook channels and [storm suppression](/docs/05-advanced-management/event-notifications#storm-suppression); complements (does not replace) `[[event_hooks]]`.
*   Exposing API/Dashboard beyond localhost — configure bind, `auth_secret` / SSO, and tokens as you would in OSS; a license does not add or remove the auth gate.
