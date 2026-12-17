---
title: "Dashboard"
weight: 5
description: "Browser Dashboard embedded in superd — the same shell for every edition."
imageZoom: true
aliases:
  - /docs/05-advanced-management/web-ui/
  - /docs/05-advanced-management/web-ui
---

The Dashboard is the browser UI for `superd`. **It is embedded in the `superd` binary** (one shell for OSS and licensed installs) — overview, programs, stack editor, events, settings, license, login, and the program **Hot Reload** action. Plugin-specific surfaces such as the **Notifications** page appear in the same shell only when the matching plugin is loaded.

## Editions

| Edition | Dashboard at `/` |
| :--- | :--- |
| **OSS** (no plugins) | **Embedded shell** — overview, logs, stack, program create/edit, license page, [core auth](/docs/02-essentials/authentication/) login. |
| **Licensed** (valid key + plugins) | Same shell; when `notify` is loaded, the **Notifications** settings pages (`/settings/notify/*`) become available. |

> [!TIP]
> The Dashboard ships with `superd` in every edition — there is no separate UI plugin to install.

## Accessing the Dashboard

**http://localhost:9002** (default; see `port` in config)

- **Loopback (default):** open until you set `auth_secret` or enable SSO. Set `auth_secret` in `conf/super.toml` to require the admin Bearer — see [Authentication](/docs/02-essentials/authentication).
- **With auth on:** sign in with `auth_secret`, a named API token (`su_…`), or SSO (the login page reads **Sign in with Signet** and links to the Signet project). Prefer generated `su_…` tokens for day-to-day login; config `auth_secret` remains usable until an Admin disables it.

## Dashboard tour

The shell uses a left sidebar (collapsible) with two groups: **Overview · Programs · Stacks · Events** and **Settings** (Admin only: General · SSO · API Tokens · Audit · Branding; **Notifications** appears when the `notify` plugin is loaded). The top bar carries a **global search** palette (<kbd>⌘K</kbd> / <kbd>Ctrl+K</kbd>) that jumps to programs, pages, and settings, plus connection state, theme, and the account menu (which shows the active credential source and license status). Pages carry a breadcrumb and a status/action header; tables share a footer pagination bar (rows per page, previous/next, `page / totalPages`).

**Custom logo:** Settings → Branding replaces the bundled sidebar logo for every operator of the instance — SVG (best), transparent PNG, JPEG, or WebP, shown 32 px tall (supply ≥128 px height), ≤1 MiB. `GET /api/v1/branding/logo` serves it publicly; `PUT`/`DELETE` are Admin.

- **Overview** — status counters, a *Needs attention* list (failing / flapping / unhealthy programs), a Viewer-safe **Security signals** card (24-hour `audit_alert` summary; see [Operation Audit](/docs/05-advanced-management/operation-audit/#alerts)), recent events, and host CPU/memory trends.
- **Programs** — the process table (search, group and status filters, pagination) and the per-program detail page at `/programs/<id>`: status hero with live tiles (CPU / memory / uptime / pid), a Logs section (live stream or file history with stdout/stderr and tail controls), an Events timeline scoped to the program, and the full read-only Configuration reference. Lifecycle actions sit in the status hero (Hot Reload, Restart, Start/Stop, extra actions).
- **New / Edit Program** — a sectioned form with an anchor rail (Run · Lifecycle · Scheduling · Health · Updates · Hooks · Logs · Depends on · Limits), completion dots, and a sticky footer; create additionally offers a read-only JSON preview of the request.
- **Stacks** — the JSON stack editor with diff/confirm before apply.
- **Events** — the global event history across every program (filters, severity chips, pagination).
- **Settings → General** (Admin only) — Web-managed runtime settings for `super.toml` fields (log level, audit retention/alerts, auth throttle, flapping thresholds, event retention, child logging). Each row shows its effective value, default, source (`Default` / `super.toml` / `Web override`), and when it takes effect; file-managed settings are listed read-only with secrets masked. See [Runtime settings](/docs/06-internals/config-reference/#runtime-settings-web-managed).
- **Settings → SSO** — Signet (OIDC) provider, client secret, ordered role rules, sessions and audit; see [SSO (OIDC)](/docs/02-essentials/sso/). An unconfigured instance opens a collapsible **Supported provider: Signet** guide (Docker quick start, issuer/public-base-URL setup, client registration, one-click **Use Signet preset**); it auto-collapses after Save & apply, and the Hide/Show choice persists. License status lives in the account menu.
- **Settings → API Tokens** — create (personal tokens default to a 90-day expiry; automation tokens default to no expiry, both editable), one-time reveal, renew, revoke, and **Disable auth_secret**; see [Authentication](/docs/02-essentials/authentication/#api-tokens).
- **Settings → Audit** (Admin only) — browse and filter the hash-chained audit stream, check chain integrity, inspect a record's JSON, and export filtered NDJSON; see [Operation Audit](/docs/05-advanced-management/operation-audit/).
- **Settings → Notifications** (💎, when the `notify` plugin is loaded) — webhook channels, routing rules, and delivery log; see [Event Notifications](/docs/05-advanced-management/event-notifications/).
