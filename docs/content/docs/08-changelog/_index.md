---
title: "Changelog"
weight: 10
description: "All notable changes to Project Super will be documented in this file."
# Old Internals "What's New in 1.4.0" page — keep bookmarks working.
aliases:
  - /docs/06-internals/whats-new-1.4.0/
---

All notable changes to **Project Super** will be documented in this page.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> Looking for what's planned next? See the public [Roadmap / Backlog](https://github.com/schiplat/super/blob/master/ROADMAP.md) (P0/P1/P2 and longer-term directions).

---

## [Unreleased]

## [1.10.3] - 2026-12-30

### Fixed

- **Manager actor hardening.** `jitter_sec` was unvalidated and could panic `chrono::Duration::seconds()` inside the unsupervised manager actor — one API call could kill the whole control plane (API/cron/restarts/health all dead while children ran unsupervised). Bounded by `MAX_JITTER_SEC`, clamped defensively in the scheduler, and the actor loop now catches per-command panics instead of dying. ([670760f](https://github.com/schiplat/super/commit/670760f))
- **cron `on_overlap=kill` false Fatal.** The overlap-kill path never marked the killed instance as stopping, so a signal-killed run fell into the failure branch and emitted `process_fatal` on every replacement. Now an intentional stop with SIGKILL escalation. ([184c5ee](https://github.com/schiplat/super/commit/184c5ee))
- **OTA `restart_policy=immediate` stall.** Only a bare SIGTERM to the main PID was sent (not the process group) with no escalation — a TERM-ignoring process stalled the upgrade forever. Now signals the group and arms the stopsecs SIGKILL watchdog. ([a707eb9](https://github.com/schiplat/super/commit/a707eb9))
- **Event webhook redirect bypass.** The webhook client followed reqwest's default redirects, so a public hook URL answering 302 to loopback/cloud metadata bypassed the first-hop URL policy and leaked the full event payload. Every hop is now re-validated. ([dd35991](https://github.com/schiplat/super/commit/dd35991))
- **Log consumer pipe abandonment.** When the log file couldn't be opened, the consumer returned and closed the read end — children died on EPIPE (Rust children run with SIGPIPE ignored) or blocked forever, losing all output. Falls back to the Stdout driver. ([083f550](https://github.com/schiplat/super/commit/083f550))
- **`max_backups=0` unbounded log growth.** Rotation was a no-op that still reset the size counter. Now truncates the active file at the threshold (supervisord semantics). ([67f484d](https://github.com/schiplat/super/commit/67f484d))
- **Audit writer throughput / executor pinning.** Per-record fsync made the drain rate disk-bound, and `log_critical` spun on a tokio worker for up to 2s — an auth-failure storm could stall the whole API. Batched fsync and the critical-log retry now yields the worker. ([58b56c7](https://github.com/schiplat/super/commit/58b56c7))
- **Supervisor import fixes.** `%(here)s` collapsed to an empty prefix on bare filenames and log-file placeholders were never expanded; duplicate INI sections/keys now warn instead of silently diverging; `%(ENV_…)` expansion no longer loops forever. ([be83e72](https://github.com/schiplat/super/commit/be83e72), [b124292](https://github.com/schiplat/super/commit/b124292))
- **CLI batch exit codes.** Batch commands reported exit 0 even when the daemon rejected every target. ([6078ef3](https://github.com/schiplat/super/commit/6078ef3))
- **CLI `--wait` false timeout.** One-shot programs that started and exited cleanly were reported as timeouts; the exit event now classifies the outcome (expected code = confirmed, unexpected = fast failure). ([f4c1f84](https://github.com/schiplat/super/commit/f4c1f84))
- **Auth/SSO.** RP-logout hint cookie Max-Age used the absolute token expiry (cookie persisted ~56 years); SIGHUP with a broken auth.db killed the daemon (unconditional handler now); settings concurrent PUTs no longer lose updates; corrupt `events.db` no longer aborts startup (quarantined and recreated); crash-backoff shift overflow capped. ([12fe237](https://github.com/schiplat/super/commit/12fe237))
- **Security.** `resolve_confined_log_path` created directories for rejected out-of-log_dir paths before validation; branding logo served with CSP sandbox; auth_secret rewrite tightens mode before write. ([c1ecd25](https://github.com/schiplat/super/commit/c1ecd25), [83f7a81](https://github.com/schiplat/super/commit/83f7a81))
- **CLI bounded timeouts & query encoding.** The HTTP client had no request timeout (wedged daemon hung every command); `--q`/`--source` values were interpolated unencoded. ([a9c6abd](https://github.com/schiplat/super/commit/a9c6abd))
- **Events API pagination.** `OFFSET` without `LIMIT` assembled invalid SQLite (500). ([a9c6abd](https://github.com/schiplat/super/commit/a9c6abd))
- **License verification.** Signing-cert expiry now gates issuance only — perpetual licenses verify after cert rotation instead of failing fleet-wide. ([607d416](https://github.com/schiplat/super/commit/607d416))
- **Dashboard.** Unified narrow scrollbars on every surface including the Monaco editor (/stacks); bottom clearance for fixed-height pages. ([2698858](https://github.com/schiplat/super/commit/2698858), [964e92f](https://github.com/schiplat/super/commit/964e92f))

### Changed

- **Tests live in dedicated directories.** All unit tests moved out of production source files into per-crate `src/tests/` directories (17 inline blocks + sibling files in core/cli/common, 11 + 13 in manager, 7 + 1 in pro). Pure move, no behavior change. ([2d14574](https://github.com/schiplat/super/commit/2d14574))

## [1.10.2] - 2026-12-28

### Performance

- **Batched, zero-copy child-log pipeline.** The per-program log consumer previously issued one tokio async write and one chrono timestamp formatting per line, throttling flood drains to ~6k lines/s per child. It now accumulates lines per 8 KiB read and issues one write per chunk (rotation checked at flush time), reads the clock once per chunk, and borrows lines on the valid-UTF-8 path. Under a 30-second, ten-process flood the per-child drain measures **~814k lines/s** (from ~6k — roughly 136×), on par with a raw-file writer while still timestamping every line, streaming to WebSocket subscribers, and rotating. A reference-implementation test (`logs_test.rs`) replays the original per-line semantics — valid/multi-byte UTF-8, CRLF, empty lines, invalid bytes, truncation, EOF tails — and asserts byte-for-byte output equality. ([1f89c21](https://github.com/schiplat/super/commit/1f89c21), [2ead928](https://github.com/schiplat/super/commit/2ead928))

### Added

- **Benchmarks documentation.** A public measurement page covering methodology, footprint scaling (50/200/500 managed processes), control-plane latency, log drain, stability, and security posture, compared against supervisord 4.2.5 and pm2 7.1.4 — fully reproducible from `tools/benchmark/` ([Benchmarks](/docs/04-production-scenarios/benchmarks/)).
- **Multilingual C2 homepages.** `zh-cn`, `ja`, `es`, and `ru` now use the same C2 landing layout as English, with localized contact forms, navbar alignment, and CTA footer links.
- **Security contact** unified to `info@open.schiplat.com` across the site contact forms and repository security docs.

### Changed

- **Release gate.** `super`, `super-pro`, and `super-manager` release workflows now call CI via `workflow_call` before creating a release or uploading assets; `rust-toolchain.toml` pins Rust 1.100.1 with `clippy` and `rustfmt`. The `super apply` examples in the docs now show the required `-f` flag.
- **Benchmark suite reliability.** Twelve fixes across the orchestrator, generator, and runner after the first full end-to-end runs: gradient work-dir nesting that measured a bare daemon, unbounded supervisord/pm2 child-log capture (disk-full on small hosts), orphaned payload sweeps across rounds, license-env guards in colocated mode, `pm2 start` daemon-race verification with retries, correct commercial plugin names (`notify`/`isolation`), and bounded child logging in generated configs.
- **Dependencies.** `jsonwebtoken` 12 with the explicit `rust_crypto` backend (pure-Rust RustCrypto — no aws-lc-rs build tooling for release targets), Rust minor-patch group and dashboard npm group bumps, `pin-project-lite` 0.2.19, and the `chrono` unmaintained advisory recorded in the audit allowlist with its migration rationale ([#66](https://github.com/schiplat/super/issues/66)). The plugins lockfile bumps `zbus` 5.19.1 for RUSTSEC-2026-0724 (D-Bus DoS via the cgroups-rs chain).

## [1.10.1] - 2026-12-18

### Fixed

- **Dashboard: creating webhooks.** The **New Webhook** dialog now saves through the full-config `PUT /api/v1/notify` endpoint instead of the update-only `/notify/channel` route, so a new webhook is created rather than failing with `400 channel not found`; inhibition rules and delivery settings are preserved.
- **Dashboard: nested dialogs.** A dialog opened while another modal is up (for example validation or save errors inside **New Webhook**) now stacks above the parent dialog and receives clicks instead of rendering behind its backdrop.
- **Dashboard: dialog-scoped errors and form fields.** Token renew / role-change failures on **API Tokens** and **Disable SSO** failures now appear inside their dialogs rather than behind the modal backdrop; **Hot Reload** errors are surfaced instead of swallowed; the duplicate **Run As Group** input on program create/edit (which overwrote the logical **Group** field) is removed; the token **Name** field is marked required.
- **SSO flow test:** avoid a second-boundary race in the token-expiry assertion.

### Changed

- **Build:** pin the Rust toolchain to **1.100.1** and drop the temporary vendored `sqlx-sqlite` patch (upstream sqlx 0.9.1 supports the required `libsqlite3-sys` range natively); the Docker build no longer copies `vendor/`.
- **Dependencies:** `nix` 0.32 and minor/patch updates for the Rust and dashboard npm dependency groups.

### Docs

- English homepage switched to the new C2 layout; refreshed documentation screenshots; paid-plugin labels limited to `notify` and `isolation`; README license notice moved to the bottom.

## [1.10.0] - 2026-12-17

### Added

- **Tamper-evident operation audit stream** (`logs/audit.jsonl`, schema 1). A hash-chained JSONL record per event (`seq`, `prev_hash`, `hash`, optional `hmac` = HMAC-SHA256 keyed via `[audit].hmac_key` / `hmac_key_file`), owner-only `0600` files, rotation at 50 MB (default), retention of rotated segments for 180 days, and chain recovery on restart. Coverage now includes every API mutation, **sensitive reads** (token list, SSO config/sessions/audit, stack, program logs, audit API), pre-handler authentication failures/denials (`auth.failed`, `auth.denied`, `auth.throttled`, `auth.unavailable`), auth lifecycle events mirrored from `auth.db` (`auth.token_created`, `auth.login_*`, `auth.config_changed`, …), system lifecycle events (`system.*`), and audit alerts (`audit.alert`). Critical events wait for queue space and are fsynced. The legacy text format remains mirrored to `logs/audit.log` for one release. See [Operation Audit](/docs/05-advanced-management/operation-audit/).
- **Audit query, export, and verification.** Admin-only `GET /api/v1/audit` (filters `from`/`to`/`event` (exact or `prefix*`)/`outcome`/`actor`/`q`, pagination), `GET /api/v1/audit/export` (NDJSON download), and `GET /api/v1/audit/verify`. CLI: `super audit verify` (offline chain/HMAC verification, `--json`) and `super audit export`. Dashboard: **Settings → Audit** page with filters, pagination, chain-integrity bar, export, and record detail.
- **Audit-driven security alerts** (`audit_alert` system event): per-IP failed-login threshold, per-IP denied-request spike, token created/renewed/revoked/role-changed, `auth_secret` disabled, and SSO config changes. Alerts are written as `audit.alert` and dispatched to `[[event_hooks]]` and the licensed `notify` plugin. Configurable under `[audit]` (`alert_failed_logins`, `alert_denied`, windows, `0` disables).
- **SSO failed sign-ins are audited.** Failed browser sign-ins (provider refusal, invalid/expired state, failed code exchange, rejected or missing ID token, exchange failures, rate limits) are recorded as `auth.login_failure` in `auth.db` and mirrored to `logs/audit.jsonl`; genuine flow failures also feed the per-IP `failed_login_threshold` alert. Role-rule rejections on the exchange and CLI device-code paths are recorded as `auth.login_denied`.
- **`[audit]` configuration section** (`retention_days`, `max_file_mb`, `dir`, `hmac_key`, `hmac_key_file`, alert thresholds).
- **Web-managed runtime settings.** A whitelist of runtime-safe core fields (log level, audit retention/size/alert thresholds, auth throttle and flapping thresholds, event-history retention, child logging) can be managed from **Settings → General** (Admin only) or `GET`/`PUT /api/v1/settings`. Precedence is Web override (`data/settings.json`, atomic owner-only write) > `conf/super.toml` > built-in default; every setting has a default, values are validated on save, changes apply live (or on the next maintenance pass / process start where noted), and `PUT` writes a `settings.updated` audit record. File-managed settings (bind/port/socket, auth secret, storage paths, audit dir/HMAC key, license, includes, event hooks) are listed read-only with secrets masked. Notify plugin settings remain separate under **Settings → Notifications** (`conf/notify.toml`, plugin API).
- **Signet OIDC SSO for the dashboard and CLI.** Sign in with **Signet** (our identity management platform), the only officially supported OIDC provider, using Authorization Code + PKCE, confidential client: provider discovery + JWKS validation, local hashed sessions in an owner-only store, ordered role rules (first match wins, default deny, roles re-evaluated per request), session list/revocation, audit trail, and the CLI device-code flow (`super login --sso`, `super auth sso status|enable|secret|test|disable`). The settings page keeps a live provider-health verdict with a warning banner when an enabled provider is unreachable, and lists recently denied identities with the reason (*no rule matched* / *email not verified*). Configured entirely in the dashboard (**Settings → SSO**) — see [SSO (OIDC)](/docs/02-essentials/sso/). Enabling SSO switches the gate off `auth_secret`, which stays dormant as the break-glass credential; named API tokens are dormant under the SSO gate as well. Authentication is a single core implementation shared by OSS and licensed installs.
- **Signet onboarding in the Dashboard and CLI.** **Settings → SSO** now opens with a collapsible **Supported provider: Signet** guide on fresh installs: Docker quick start (PostgreSQL + `schiplat/signet`), issuer / public-base-URL setup, **Applications → Register Client** field-by-field, a one-click **Use Signet preset** (`openid profile email groups`, `groups` claim, `client_secret_basic`), and Signet-specific discovery-failure hints. The guide auto-collapses once SSO is configured and the Hide/Show choice is remembered. The SSO login page reads **Sign in with Signet** / **Identity by Signet · open source**; `super auth sso status` and `super login --sso` print a Signet link. See [SSO (OIDC)](/docs/02-essentials/sso/).
- **`GET /api/v1/auth/me`** — the caller's identity (name, role), gateway-agnostic.
- **Token purposes, in-place role changes, and credential source.** Tokens now carry a `purpose`: `personal` (dashboard sign-in credential when SSO is off; unique name among live personal tokens; dashboard default 90-day expiry) or `automation` (CLI/CI; the default when `purpose` is omitted). An Admin can change a live token's role without re-issuing the secret — dashboard **Role** or `PUT /api/v1/auth/tokens/{id}` with `{"role":"…"}`; the change applies to the next request and is audited as `auth.token_role_changed` (plus a security alert). `GET /api/v1/auth/me` reports the credential source (`secret` / `token` / `sso` / `local`), shown in the account menu. The dashboard login accepts a personal token, the static secret, or SSO.
- **Named API tokens** (`su_…`, `super token list/create/revoke`, `GET/POST /api/v1/auth/tokens`, `DELETE …/{id}`, `POST …/{id}/renew`) with their own **Settings → API Tokens** page. Each token carries its own role — viewer / operator / admin for real credentials — with SHA-256-only storage in `data/auth.db`, one-time plaintext reveal, per-token last-used tracking, immediate revocation, token **renewal** (same id/role, old secret invalidated at once), an optional **custom expiry date** (`--expires <days>` in the CLI; expired tokens stop authenticating immediately but stay listed with an `expired` badge), and an Admin-only management plane. Admins can also **disable `auth_secret`** (`POST /api/v1/auth/secret/disable`) after creating an Admin token; revoking all Admin tokens re-enables it automatically.
- **Operation audit stream built into core.** `superd` appends every authenticated API mutation, sensitive read, auth failure/denial, auth lifecycle event, and system lifecycle event to the hash-chained `logs/audit.jsonl` in **every** edition — see [Operation Audit](/docs/05-advanced-management/operation-audit/).
- **`/auth/status` reports `secret_source`** (`config` / `generated` / `placeholder`) so the settings page can say where the break-glass credential lives, alongside a Break-glass credential card.
- **Custom sidebar logo** (Settings → Branding): upload an SVG/PNG/JPEG/WebP (≤1 MiB; shown 32 px tall — ≥128 px source height recommended) and every operator's sidebar uses it; reset returns to the bundled logo. The logo GET is public (the sidebar renders it with a plain `<img>`), writes are Admin. The sidebar brand row also gained a collapse toggle that leaves the rail when collapsed — the expand affordance lives in the top bar.
- **Sign-out closes the loop.** RP-initiated logout (`GET /api/v1/auth/oidc/logout`) ends the provider session via its `end_session_endpoint` and returns the browser to the login page; provider-initiated revocation follows `OpenID Connect Back-Channel Logout` (`POST /api/v1/auth/oidc/backchannel-logout`, the signed logout token is the credential), so disabling a user at the IdP revokes their superd sessions immediately instead of at session expiry. The settings page shows all three URIs an IdP registration needs, and the connection probe reports issuer match, token endpoint, end-session support, and the negotiated client auth.
- **`/api/v1/events/stats`** accepts `from`/`to`/`event_type`/`q` so summaries match filtered event lists.
- **Overview "Security signals" card.** The dashboard Overview shows a Viewer-safe 24h summary of audit alerts, grouped into failed logins, denied requests, token changes, and auth/SSO changes. Core mirrors each `audit_alert` (rule id + summary only — no actor/IP/detail) into the event history as a derived record, so the card reads only from `/events` and never touches the Admin-only, sensitive `/api/v1/audit` stream. This is an operational signal, not a compliance status.

### Changed

- **Notify plugin config hardening.** `conf/notify.toml` is written atomically (owner-only temp file → backup to `conf/notify.toml.bak` → rename) and tightened to `0600` at startup; saves validate channel IDs (unique, non-empty), names/types, custom Handlebars templates, `delivery_keep_days` (`0–3650`), and the webhook URL policy before touching the file. Only Admin receives plaintext channel secrets — Operator/Viewer see `********`, and saving a masked placeholder preserves the stored value. `GET /api/v1/system/notify` is now audited as a sensitive read, config saves log the actor without secret values, `super doctor` audits `notify.toml` and its backup as secrets, and delivery retention can be edited inline on the **Delivery** page (Admin/Operator). Per-channel custom templates can be edited from the Webhook dialog (**Advanced**) with server-side compile validation, a generic default template (shown as placeholder and insertable in one click), and a link to the [template variables reference](/docs/05-advanced-management/event-notifications/#template-variables); the Delivery page shows the file-managed `delivery_db` path read-only. The Notifications header action now follows the resolved role, so **New Webhook** / **New Rule** appear on a hard refresh.
- **Auth event retention raised** to **180 days / 500,000 rows** in `data/auth.db` (was 30 days / 50,000 rows), matching the operation audit stream.
- **Personal tokens default to a 90-day expiry** in the dashboard create dialog (the “No expiry” option remains available).
- **Operation audit documentation** rewritten around the JSONL stream, integrity, query/export/verify, alerts, and deployment notes.
- **Dashboard redesign.** Left-sidebar shell (Overview · Programs · Stacks · Events · Settings), global search (<kbd>⌘K</kbd> / <kbd>Ctrl+K</kbd>) for programs, pages, and settings, content breadcrumbs and status/action headers, rebuilt Overview page (status counters, Needs attention, recent events, host CPU/memory trends), global Events timeline with filters and pagination, rebuilt create/edit forms with an anchor rail and sticky footer, and a program detail page with a Runtime | Configuration tab split and a pinned lifecycle bar. Tables share a Delivery-style footer pagination bar. Same field sets and payloads.
- **Notify pages and Hot Reload moved into the shell.** The Notifications settings pages (`/settings/notify/*`) are part of the embedded dashboard and appear only when the `notify` plugin is loaded (capability-gated). **Hot Reload** (`SIGHUP`) is a program action in the shell's overflow menu.
- **Program detail page** moves to `/programs/<id>` (the drawer remains as a quick peek); `?detail=<id>` deep links redirect there.
- **License entry** now lives in the account menu only (removed from the settings group).
- **Plugin set consolidated.** Only `notify` and `isolation` remain commercial plugins; authentication, RBAC, SSO, the operation audit log, and the dashboard are built into the OSS core.

### Breaking & behavior changes

- **Auth is one core gate in every edition.** The licensed `security` plugin no longer takes over authentication; `AuthMode` is `none` / `secret` / `sso` only. SSO, named tokens, and `auth_secret` behave identically with or without a license.
- **`security` and `ui` plugins are retired.** Existing licenses that still grant `security` / `ui` keep working — those grants are treated as no-ops (no warning, no file required, startup is not blocked). Remove `security.*` / `ui.*` from `plugins/` and stop expecting `__SUPER_PLUGINS__` or `/api/v1/plugins/ui/*`.
- **Plugin HTTP ABI bumped to v3** (`HTTP_PLUGIN_API_VERSION` 2 → 3): `SuperPluginHttpV1` drops `authenticate` / `authorize` / `audit_request`; plugins only implement `init` / `handle_api` / `list_routes`. The UI plugin ABI (`SuperPluginUiV1`) is removed. Third-party plugins must be rebuilt.
- **Licensed startup no longer requires `security` or `auth_secret`.** A valid key loads its granted plugins; non-loopback binds still require an auth gate (`auth_secret` or SSO).
- **Token prefix unified to `su_…`.** Tokens issued by the retired `security` plugin (`sk-…`) are not migrated — create new tokens after upgrading.
- **Auth state lives in `data/auth.db` only.** Tokens, SSO config, sessions, `auth_secret_disabled` (`auth_settings` table), and auth audit events share one store. `data/security.db`, `data/auth_settings.json`, and the legacy `data/tokens.json` import are no longer read.
- **Operation audit moved to core** — written by `superd` to `logs/audit.jsonl` (authoritative, hash-chained) with a legacy `logs/audit.log` mirror; ordinary reads are not logged, sensitive reads are.
- **Dashboard routes:** `/tokens` redirects to `/settings/tokens`; `/settings/authentication` redirects to `/settings/sso`.

### Fixed

- Patched transitive Rust dependencies flagged by RustSec: `curve25519-dalek`, `serde_json`, `url`, `tokio`, `rustix`, and Manager's `lettre`. The throwaway SSO/OIDC RSA test fixture is now tracked so `cargo test --workspace` works on a clean clone; Manager's `ed25519-dalek` moved to 3.0.
- Patched dashboard runtime npm dependencies (`dompurify` / `monaco-editor`) and Manager UI build dependencies (`vite`). Remaining npm advisories are test-only and require a breaking `@vue/test-utils` downgrade.
- Fixed the Pro CI script's benchmark path after the workspace moved to `tools/benchmark`.
- Pre-handler authentication failures and denials (`auth.failed`, `auth.denied`, `auth.throttled`, `auth.unavailable`) are now written as critical audit records (wait for queue space and are fsynced), matching the documented guarantee for `auth.*`.
- `super doctor` also audits the permissions of the audit directory, `audit.jsonl*` / `audit.log*` segments, and `[audit].hmac_key_file`.
- Credential-bearing files (snapshot temp file, CLI config, SQLite sidecars) are created owner-only instead of tightened after writing.
- `super doctor` audits permissions on every sensitive path (config, snapshot, event store and sidecars, auth store) and flags group/world access.
- Events summary totals now respect the same filters as the event list.
- **Lifecycle hooks are capped at 30 s and timed out hooks are killed** (process group, no orphaned children); event hooks that time out are killed with their children too instead of being left running. `pre_start` / `pre_stop` run off the manager actor, so a slow script no longer stalls API commands, event handling, or other programs' lifecycle work; the spawn/stop continuation resumes when the hook reports back, and shutdown waits for pending `pre_stop` hooks before its exit deadline.
- **Per-instance resource metrics.** CPU and memory are sampled and stored per PID, so overlapping instances of a scheduled task (`max_concurrent > 1`) each keep their own values; program summaries and Prometheus export sum across all running instances.
- **Scheduled-task `Stopped` status waits for the last instance.** A stopping instance exiting no longer broadcasts `Stopped` while sibling instances are still running.
- **Extension callbacks run on the blocking pool** (`before_start`, `on_update`), matching `after_start` / `after_stop`.
- **`config.user` switching works again** — the target user and supplementary groups are resolved before fork, and `oom_score_adj` reset, `setgroups`, `setgid`, `setuid` run in one `pre_exec` closure in that order (applying `Command::uid()`/`gid()` before `pre_exec` made `initgroups` fail with EPERM and left `oom_score_adj` unwritable after setuid).
- **`[include].files` stays confined to `SUPER_ROOT`.** Patterns containing `..` are rejected and every matched entry is canonicalized and re-checked, so relative/absolute traversal and symlinks pointing outside the root can no longer inject stack files.
- **Multi-instance health and stop handling is per PID.** Health probes are attributed to the instance that sent them (a failing scheduled-task instance no longer marks/restarts its siblings), and the SIGKILL timeout watchdog escalates for every signalled instance, not just the primary.
- **Renaming a program rewrites inbound `depends_on` references** so dependents keep resolving instead of becoming dangling WAITING.
- **Custom log paths are resolved before spawning** — a path-resolution failure aborts the start cleanly instead of leaving an unmanaged child process.
- **Cron catch-up batches respect `max_queued`** — a batch of missed runs is dropped when `queued + runs` would exceed the cap instead of overshooting it, and `on_overlap = kill` checks queue admission before terminating the oldest run (a dropped firing no longer kills a healthy running instance).

## [1.9.4] - 2026-11-19

Hotfix on top of 1.9.3: **upgrading from 1.9.2–1.9.3 is recommended** — 1.9.2 shipped a broken web dashboard (security-header CSP regression) and 1.9.3 still carried a broken Stack Editor page.

### Fixed

- **Stack Editor loads its editor again (second 1.9.2 CSP casualty).** Monaco was fetched at runtime from a public CDN, which `script-src 'self'` blocks — the page showed "load failed" and never mounted an editor. Monaco is now self-hosted: the dashboard build copies `monaco-editor/min/vs` into the bundle and the editor loads it same-origin (also makes the dashboard work offline / air-gapped).
- **ui-plugin assets no longer shadow the OSS embedded dashboard.** With a `ui` plugin loaded, an asset the plugin did not embed (for example the self-hosted `/monaco/…` tree) returned 404 because the plugin branch never fell through. Plugin assets keep precedence; a miss now serves the OSS embedded dashboard's asset, and only document-style SPA fallbacks prefer the plugin's index.html.

## [1.9.3] - 2026-11-19

Hotfix release: **upgrading from 1.9.2 is strongly recommended** — the security headers shipped in 1.9.2 broke the web dashboard for every install.

### Fixed

- **Dashboard loads again under the security headers (regression in 1.9.2).** The CSP added in 1.9.2 used `script-src 'self'`, which browsers enforce against *inline* scripts — including the configuration block superd injects into index.html (`window.__SUPER_CONFIG__` / `__SUPER_PLUGINS__`). The shell therefore booted without its edition/auth flags, and Licensed instances lost their Pro pages (Tokens, Notifications, Hot Reload). `script-src` now also allows `unsafe-inline` for that injected block (a static CSP cannot pin a per-response hash of the injected values); external scripts remain same-origin and `object-src 'none'`, `base-uri 'none'`, `frame-ancestors 'none'` keep the high-value vectors closed.

### Test reliability

- **`test_ota_no_health_check_instant_crash_rolls_back` no longer races spawn latency.** Its no-probe OTA commit dwell was `startsecs = 3` — the same order of magnitude as fork→exec latency under full-suite parallel load (observed: a bare `#!/bin/sh` exiting 1 took 3.85 s to spawn-and-exit on a loaded runner), so the crash could land after the commit and skip the rollback the test asserts. The window is now `startsecs = 10`, ~2.5× the observed worst case. Test-only; no product change.

## [1.9.2] - 2026-11-19

A correctness-and-hardening release from a full security audit: 4 crash/correctness fixes and 12 security/robustness fixes, each covered by regression tests.

### ⚠ Breaking & behavior changes — read before upgrading

- **Graceful shutdown preserves autostart.** `super shutdown` (and SIGTERM) used to reuse the manual-stop path, so every running program came back with `autostart = false` plus an operator hold-stop: after a daemon restart, autostart services stayed down, and whether the flipped flags even reached disk depended on a background save racing process exit. Shutdown now stops children without touching their start-at-boot flags and persists the snapshot deterministically. Explicit `super stop` semantics are unchanged.
- **OTA upgrades respect operator hold-stops.** An OTA on a program stopped with `super stop` no longer starts it and no longer re-enables autostart — the artifact is still delivered and swapped, and the pending verification commits whenever the program is next started. Previously the upgrade silently started the program and booted it on every future daemon restart. `restart_policy=immediate` still starts programs that are merely not running; only an explicit operator stop is honored.
- **Masked environment values are rejected on write.** Stack exports taken without admin rights carry `********` placeholders for secret-looking env keys; re-applying such output used to overwrite the real secrets with the literal mask. Create, update, and stack apply now reject env entries that carry the mask on secret-named keys (non-secret keys may legitimately hold `********`).
- **Event-hook webhooks enforce the outbound URL policy.** `[[event_hooks]]` entries with a `url` can no longer target cloud-metadata (`169.254.169.254`, `metadata.google.internal`, Alibaba's `100.100.100.200`) or link-local addresses — previously an attacker who could write `super.toml` could harvest instance credentials. Loopback and private-LAN receivers stay allowed (local alert pipelines are first-party integrations). Separately, OTA downloads and HTTP health checks now re-validate **every redirect hop**, so a public URL that 302-redirects to a private or metadata address is refused instead of fetched.
- **Plugin HTTP responses fail closed instead of truncating.** A plugin response larger than the host buffer (now 256 KiB, up from 64 KiB) answers 502 with the standard error envelope; the authenticate context buffer (8 KiB) likewise refuses oversized answers with 500 instead of trusting a truncated user context. Honest large-payload streaming needs a future HTTP plugin ABI bump.
- **Dashboard responses carry baseline security headers** — `Content-Security-Policy` (same-origin, `style-src 'unsafe-inline'` for the Vite runtime), `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, and `Referrer-Policy: no-referrer`. API, `/health`, `/metrics`, and `/ws` responses are untouched.

### Fixed

- **Duplicate process-exit events no longer drop live instances.** A manual force-stop and the real process reap can both report the same exit; the manager used to fall back to removing the *primary* runtime entry when the reported pid matched nothing, orphaning a still-running sibling (with `max_concurrent > 1`) or a freshly restarted instance — status showed Stopped while the process ran, and its exit was never handled. Unmatched exit events are now ignored.
- **`numprocs` is capped at 256.** Expansion happens inline in the manager loop, so one request with `numprocs = 4294967295` stalled the whole daemon. Create, stack apply, and include files now reject values over the cap before any expansion.
- **Stack export round-trips scheduling fields.** `GET /api/v1/stack` dropped `on_overlap`, `catchup`, `jitter_sec`, `max_concurrent`, `max_queued`, and `kill_after_secs`, so an export → apply cycle silently reset every cron policy to defaults despite the documented round-trip guarantee. Multi-instance programs export as one service per final name (`worker-0` …), which re-applies in place.
- **Restart, health-restart, and the shutdown-deadline SIGKILL signal the process group**, matching the stop paths. A leader that spawned its own children never received the leader-only SIGTERM, then the stopsecs watchdog SIGKILLed the whole group — services with descendants now restart cleanly.
- **Cron catch-up counting is bounded** (12 slots per trigger). A per-second schedule after a long outage used to make the scheduler iterate millions of missed slots inside the manager loop in a single tick; consumers never use an exact count beyond the catch-up cap (10).
- **`GET /api/v1/programs/{id}/logs` scans backwards** in bounded chunks instead of loading the entire log file into memory per request (8 MiB scan budget; past it, the last lines of the budgeted tail are returned).
- **Event queries clamp `limit` to 5000 rows** — `limit` at `u32::MAX` used to select the whole retained table in one serialized response; pagination still reaches the rest.
- **Pidfile claims are atomic** (`O_CREAT|O_EXCL` plus an exclusive `flock` held for the process lifetime). Two concurrent starts could both pass the old check-then-create window and silently double-start; a stale pidfile is still reclaimed, a live holder still refuses the start.
- **The failed-auth throttle aggregates IPv6 peers per /64.** Keyed on the exact address, a client rotating addresses inside one subnet reset the failure counter on every hop and could brute-force indefinitely; distinct subnets still throttle independently.

### Dependencies

- **Rust:** `rand` 0.9.5 → 0.10.3 (major — code migrated: the OS generator is now `SysRng`, still the getrandom-backed OS CSPRNG; `TryRngCore` → `TryRng`; `random_range` lives on the `RngExt` trait), `colored` 2.2.0 → 3.1.1 (major — MSRV 1.80), `hostname` 0.3.1 → 0.4.2 (major), plus the minor/patch group `uuid` 1.29.2, `toml`, `flate2`, `zip`. Transitive copies of `rand` 0.8/0.9 remain only behind build-time (`phf`/`cron`) and WebSocket client (`tungstenite`) paths — not in any key/license code path.
- **Dashboard (npm):** `axios` 1.21.1 (pulls the `follow-redirects` CVE fix), `cronstrue` 3.39, `tom-select` 2.7, `vue` 3.5.45, `tailwindcss`/`@tailwindcss/vite` 4.3.5, `vite` 8.3.7, and dev-only `jsdom` 30 → 31.

### Documentation

- `SECURITY.md` now states plainly that `install.sh` checksums guard transport integrity only (the `SHA256SUMS` ships from the same release channel) and that a `--token` flag is visible in the local process list while the command runs; the [authentication guide](/docs/02-essentials/authentication/) links the `super login` / `SUPER_TOKEN` alternatives.

## [1.9.1] - 2026-11-13

### Fixed

- **From-source Docker builds work again.** `packaging/docker/Dockerfile` now copies `vendor/` into the build context. The workspace patches `sqlx-sqlite` to that path, so `make docker` failed on 1.9.0 with `patch location ... does not contain packages matching sqlx-sqlite`. Published images were unaffected (they are assembled from prebuilt release binaries), and the `superd`/CLI release binaries themselves were already built against the patched SQLite.

### Notes

- Commercial plugin bundles are rebuilt in lockstep with this release; see their release notes for details.

## [1.9.0] - 2026-11-13

### ⚠ Breaking & behavior changes — read before upgrading

- **Licensing now uses a root-key certificate chain.** Every license carries its signing-key certificate; `superd` verifies it against the root public key embedded at compile time. Rotating a signing key no longer requires a new `superd` release, and the previous embedded-keyring / Manager keyring fetch path was removed. Licenses issued in the previous keyring format must be re-issued.

### Added

- **`super add --no-autostart`.** `--autostart` is a flag and does not take a value, so `super add --autostart false -- cmd` silently created a program whose command was the literal `false`. The new flag disables auto-start explicitly. See the [CLI reference — `add`](/docs/06-internals/cli-reference/#add).

### Fixed

- **Hot-update failures for `resource_limits` are no longer silent.** The licensed `isolation` plugin used to ignore every cgroup write error during a live update, so `super update --cpu/--memory` could return success while `cpu.max`/`memory.max` were unchanged. Write failures (and a missing controller) now fail the update with a non-2xx response. Adding limits to a program that was started without them is therefore reported as an error instead of a no-op — restart it with limits. See [Resource Isolation — Hot-update limits](/docs/05-advanced-management/resource-isolation/#hot-update-limits-no-restart-for-cpu-quota).
- **`memory_oom_kill` events carry the killed pid and real usage.** The confirmation is emitted after the process exits, when `memory.current`/`memory.stat` have already collapsed, so alerts used to report `pid: null` and ~0 MiB. It now reports the pid plus peak usage (`memory.peak` when available, otherwise the last live sample); `anon_bytes` is the last observed value (`0` if the kill happened before the first poll). See [Events — types](/docs/03-orchestration/events/types).

### Documentation

- Documented that `restart_policy=signal*` cannot work for shell-based programs when `superd` itself was started with SIGHUP ignored (for example under `nohup`): children inherit `SIG_IGN` and POSIX shells refuse to trap it. Run `superd` under systemd for hot-reload policies. See [OTA updates — Verification tips](/docs/03-orchestration/ota-updates/#verification-tips).

## [1.8.3] - 2026-11-07

### Changed

- **CLI commands now exit non-zero when the daemon rejects a request or is unreachable.** Previously most commands (`list`, `info`, `add`, `update`, batch start/stop/restart/remove/signal, `apply`, `export`, `reload`, `logs`, `events`, `token`, `shutdown`) printed `Error: …` but still exited 0, so scripts, cron jobs, and CI gates could not detect failures — `super list || alert` never fired. These commands now print the daemon's error message (the JSON `message` field when present) and exit 1. A declined batch-confirmation prompt ("Aborted.") still exits 0, and usage errors keep clap's exit code 2. See the [CLI reference — exit codes](/docs/06-internals/cli-reference/#exit-codes).
- **Batch commands with `--wait`/`--wait-healthy` now exit non-zero when verification fails.** `start`/`stop`/`restart` poll every affected program after the daemon accepts the action; a program that never reached the target state (timeout, crash, backoff) previously printed a "Verification warning" but the command still exited 0, so deploy scripts proceeded on an unconfirmed state. They now mirror `super reload --wait`: per-program failures print to stderr and the command exits 1.
- **Test reliability: the OTA integration tests no longer race process spawn under full-suite parallel load.** `test_ota_restart_policy_signal_hup` triggered `restart_policy = signal:hup` 0.6 s after creating the program — under load the forked shell had not yet installed its HUP trap, so the signal hit the default action and killed it (`sig=1`), the OTA rolled back, and the test timed out (~1 run in 2). It now waits for the script's ready marker before triggering, and polls for the running state instead of sleeping. `test_ota_no_health_check_instant_crash_rolls_back` raced the `startsecs` verification window the same way (failures were 3/3 under load): its bad binary now exits immediately, so the crash lands inside the window deterministically. Both tests additionally report a state snapshot plus the daemon's recent events (exit code, signal, retry count) on failure. Full `super-core` suite green in 8/8 consecutive runs.
- **Test reliability: two remaining timing flakes deflaked.** `start_period_absorbs_early_failures` asserted "no restart" up to the exact 5 s start_period boundary, but that clock starts on the manager side while the assertion anchors to the test's PID detection — any spawn-detection lag shifted the two windows apart and tripped the assert on loaded runners. The assertion now covers the first 4 s (a broken grace would still fire at ~t+2 s and be caught), and `test_ota_restart_policy_signal_hup`'s spawn-readiness budget doubled to 60 s.
- **Dashboard internals move to Tailwind CSS v4 and reka-ui primitives** for `UiDialog`/`UiSwitch` (the shadcn-style component layer). Visual design is unchanged; dialogs gain focus trapping, initial focus, and full ARIA wiring, and switches gain keyboard toggling (Space). Shadow scale renames (`shadow-sm` → `shadow-xs`, bare `shadow` → `shadow-sm`) were applied across templates — rendering is unchanged. `tailwindcss-animate` is replaced by `tw-animate-css`.

### Dependencies

- **Dependency refresh across the board** (all breaking 0.x-line upgrades migrated in-repo, no public API or behavior change): `rand` 0.8 → 0.9 (`OsRng` moved to `TryRngCore`, `thread_rng`/`gen_range` → `rng`/`random_range`), `sysinfo` 0.39 → 0.40 (fallible constructors — the resource monitor retries init instead of dying silently), `nix` 0.27 → 0.31 (daemonize uses the new `dup2_stdin/stdout/stderr` helpers), `libloading` 0.8 → 0.9, `cron` 0.15 → 0.17, `sqlx` 0.8 → 0.9 (dynamic event-filter SQL audited and asserted via `SqlSafeStr`), `zip` 9.3.

## [1.8.1] - 2026-11-02

### Changed

- **Observability for the auth behaviors introduced in 1.8.0.** A lockout by the failed-auth throttle now logs `warn` (peer, threshold, window) — until now it only produced 429s with no server-side trace; REST requests that still carry `?token=` get a 401 whose message says where the token belongs, plus a server-side `warn`, instead of a bare 401; and every state-persistence failure (`flush_to_disk`, which includes the new fsync) logs an `error` instead of being discarded at nine call sites — including the start/stop/hold paths that promise a crash cannot resurrect a stopped program.
- Test reliability: `test_webhook_hook_posts_json` ran on a single-threaded runtime and could starve its own HTTP client behind a blocking join — flaky on slow runners. It now uses a multi-thread runtime and joins off-thread (~0.2 s instead of ~5 s).

## [1.8.0] - 2026-11-02

### ⚠ Breaking & behavior changes — read before upgrading

- **`?token=` is no longer accepted on REST endpoints** (only on `/ws`). Scripts and cron jobs that passed the Bearer secret as a query parameter now get `401` — switch them to the `Authorization: Bearer …` header. See [Changed](#changed).
- **Webhook channels can no longer target loopback or cloud-metadata addresses** (`notify` plugin). Existing `conf/notify.toml` channels pointing at `localhost` fail validation on save and on every send — move self-hosted receivers to a LAN address (`10.x` / `172.16.x` / `192.168.x` keep working). See [Security](#security) and the [webhook URL policy](/docs/05-advanced-management/event-notifications/#webhook-url-policy).
- **The placeholder `auth_secret` (`CHANGE-ME-BEFORE-EXPOSE`) no longer authenticates on non-loopback binds.** Exposed deployments that kept the placeholder must configure a real secret, or read the generated one from `data/auth_secret.generated` / `docker logs`. See [Changed](#changed) and [Authentication](/docs/02-essentials/authentication/).

Behavior notes (configurable, not breaking):

- Failed-auth throttling can lock out an IP that shares a NAT or proxy with an offender — tune `[server].auth_max_failures` / `auth_failure_window`, or set `auth_max_failures = 0` to disable.
- The Dashboard SPA answers only document requests: probes to `/health/`, `/metrics/`, or extension-bearing paths return `404` — point monitors at the real endpoints.
- **Compatibility is preserved otherwise:** the plugin C ABI, the REST API shape, the snapshot format, and 1.7.x licenses and plugins are all unchanged — superd 1.8.0 loads 1.7.1 plugins, and existing licenses keep verifying.

### Security

- **Outbound URL hardening.** Every URL superd fetches (OTA artifacts, health probes, notification webhooks) is now parsed with the WHATWG URL parser — the same rules the HTTP client applies — before the policy check, so the host that is *checked* is the host that is *connected to*. Previously the hand-rolled host extraction compared raw spellings: `2130706433`, `0x7f000001`, or `0177.0.0.1` slipped past the loopback block and `2852039166` past the metadata block while the client still connected to `127.0.0.1` / `169.254.169.254`; bracketed IPv6 literals were rejected wholesale as "missing host". OTA now also judges IPv4-mapped IPv6 literals as the IPv4 they reach.
- **Webhook targets are policed (`notify` plugin).** Channel URLs are validated when saved **and re-validated on every send**: loopback (`localhost`, `127.0.0.0/8`, `::1`), unspecified, and cloud-metadata targets — `169.254.0.0/16` (AWS/GCP/Azure/DigitalOcean metadata, ECS task credentials), `metadata.google.internal`, Alibaba Cloud `100.100.100.200`, GCP IPv6 `fd00:ec2::254` — are rejected, and hostnames are resolved and held to the same rules. A compromised `conf/notify.toml` can no longer aim deliveries at the daemon's own API or the host's cloud credentials. LAN and public addresses stay allowed. See [Event Notifications — webhook URL policy](/docs/05-advanced-management/event-notifications/#webhook-url-policy).
- **`ctutils` bumped to 0.4.6** (RUSTSEC-2026-0385, non-constant-time comparisons in the previous release).

### Added

- **Failed-auth throttling** (`[server].auth_max_failures`, default `20`; `[server].auth_failure_window`, default `60`). Repeated 401s from one peer IP — against the OSS Bearer secret or the security plugin alike — are locked out for the rest of the window with `429` responses (`0` disables). Keyed by socket peer address; Unix-socket connections are never throttled.
- **Throttle ordering: a valid credential always authenticates.** The lockout probe now runs *after* credential verification, so a correct Bearer (or Access Token) still works — and clears the failure counter — even while its IP is locked out; only requests that failed authentication are gated. `GET /api/v1/auth/status` is now anonymous-readable under the security plugin (matching OSS core auth), so the Dashboard's capability discovery no longer produces 401s before login.
- **Shell completions.** `super completions <bash|zsh|fish|elvish|powershell>` (alias `completion`) prints a completion script generated from the same definition as `super --help`, so subcommands, aliases (`ls`, `rs`, `rm`, `log`), and flags stay in sync with the installed binary; it needs no daemon or credentials. `install.sh` now writes bash, zsh, and fish scripts under `$PREFIX/share` (skip with `--no-completions`). See [CLI Reference — completions](/docs/06-internals/cli-reference/#completions-alias-completion).

### Changed

- **Snapshot saves now `fsync` the temp file before the atomic rename.** A power loss right after saving `data/snapshot.json` could previously leave the file empty or partial on some filesystems; the `.json.bak` recovery copy remains as a second line of defense.
- **`?token=` is accepted only on the WebSocket endpoint (`/ws`) and is percent-decoded.** REST calls must send `Authorization: Bearer …`, keeping secrets out of proxy/audit logs. The Dashboard and `super logs --follow` now percent-encode the token (`encodeURIComponent` semantics), so secrets containing `&`, `+`, `%` or `/` round-trip correctly instead of being truncated.
- **`super reload` warns about settings that need a restart.** `[server].host`, `port`, `socket`, `socket_only` and `auth_secret` are read once at startup; changing them and reloading used to succeed silently without taking effect — the reload now logs a `restart required` warning naming the changed keys.
- **Placeholder `auth_secret` values (`CHANGE-ME-…`) no longer authenticate on non-loopback binds.** The Docker image and examples ship a placeholder so superd can start out of the box; since it is public knowledge, superd now generates a random **ephemeral admin secret** instead on any non-loopback TCP bind, persists it at `data/auth_secret.generated` (mode 0600, stable across restarts) and prints it once to the log. Loopback and socket-only runtimes keep the placeholder with a startup warning, and a real configured secret always wins. `super check` warns about placeholders. See [Authentication](/docs/02-essentials/authentication/).

### Fixed

- **Dashboard SPA fallback only answers document requests.** Non-GET requests, `/health/`, `/healthz`, `/metrics/`, missing hashed assets and any path with a file extension now return 404 instead of `index.html` — a probe to `/health/` could previously look healthy and browsers were handed HTML where they expected a module.
- **Plugin UI bundles are cache-busted per plugin build.** `superd` advertises `ui@<build_id>` and the shell loads `/api/v1/plugins/ui/ui.js?v=<build_id>`, so upgrading the `ui` plugin no longer leaves browsers on a year-long immutable cache of the old bundle.
- **`ui` plugin release builds embed the Pro UI bundle again.** The 1.7.x release artifact served 404 for the plugin's own UI assets because the bundle was only picked up in debug builds; debug builds also handed an owned buffer across the C ABI (use-after-free, served as zero-filled HTML) — only borrowed `'static` data crosses the boundary now.
- **`security` plugin token store: disk and memory always agree.** The store used to mutate memory first and save second, so a failed write left a revoked token gone from memory but still on disk — resurrected after a restart — while a freshly created token could vanish. Writes now persist to a 0600 temp file, `fsync`, and rename before the in-memory swap.
- **`super check`, `super keyring`, and `super completions` run before `~/.super/cli.json` is loaded.** A missing or malformed CLI config no longer blocks commands that need neither a daemon nor credentials.
- **Docker image `HEALTHCHECK` works on the distroless runtime.** It now probes `http://127.0.0.1:9002/health` with the bundled `busybox wget` (there is no `curl` in the image), so `docker ps` and Compose health conditions report `healthy` once superd is serving.

### Documentation

- New **Transport security (TLS)** section in [Authentication](/docs/02-essentials/authentication/): superd serves plain HTTP; how to front it with a TLS-terminating reverse proxy (nginx sample with WebSocket settings), and how the auth throttle interacts with proxies.

### Dependencies

- **Rust:** `toml` 1.1 (TOML 1.1 spec), `reqwest` 0.13 — **native-tls is pinned**, so TLS keeps using the OS trust store exactly as before (0.13 defaults to rustls otherwise), `ed25519-dalek` 3 (license verification only; signatures and key formats are unchanged), `utoipa` 6 with Swagger UI 10 behind `enable_docs`, `comfy-table` 8, `tower-http` 0.7, `sysinfo` 0.39, `base64` 0.23, `sha2` 0.11, `zip` 9.2. `cargo audit` is clean.
- **Dashboard:** Vite 8, vue-router 5, Pinia 4, `@vueuse/core` 15, `uuid` 14; `npm audit` reports no runtime findings.

## [1.7.1] - 2026-10-22

### Security

- **OTA archive extraction now builds against `zip` 9.0.5** (RUSTSEC-2026-0367, -0368, -0369 — symlink and Unix-permission handling in `ZipArchive::extract`). Super's extractor never used the affected APIs — it rejects path-traversing members, never materializes symlinks, and never restores archive permission bits — so no shipped release was exploitable. The bump removes the flagged dependency from the tree, moves the archive backends to pure-Rust implementations, and keeps `cargo audit` clean including build dependencies.
- **Lockfile refreshed to `rustls` 0.23.46 / `rustls-webpki` 0.103.16** (RUSTSEC-2026-0346, -0347, -0348, -0349, -0382). Super's TLS clients use the OS trust store via native-tls, so these crates were not part of the compiled graph; the refresh is lockfile hygiene that keeps the CI advisory gate green.

## [1.7.0] - 2026-09-27

### Added

- **Cron runtime cap (`kill_after_secs`).** Scheduled runs can now be bounded in wall-clock time: when a run exceeds the cap, the supervisor terminates it through the standard graceful path (SIGTERM, then SIGKILL after `stopsecs`) and records a `cron_overtime_kill` event; the schedule keeps firing. Overtime kills are not counted as failures, and cron jobs remain exempt from flapping detection. Set per program via stack files, `super add/update --kill-after-secs`, the API, or the Dashboard cron section. `0` disables.
- **Transactional installs with rollback.** `install.sh` stages binaries beside their destinations and promotes them with same-filesystem renames — the previous pair stays in place until both new names are live. Every config/profile write (instance root, `env.sh`, login hooks, `/etc` drop-ins) is journaled for exact restore, and systemd, launchd, and rc.d installs snapshot the prior unit / plist / rc.d state and roll back service, binary, and file changes on any failure. The install smoke injects failures through PATH-local `systemctl` / `launchctl` / `service` doubles and asserts byte-exact restoration.

### Changed

- **Project Super is production-ready; the public beta is concluded.** The public GA checklist is met in full: panic-free handling of malformed config and API input (the remaining startup `expect`s are removed), transactional OTA and installs, fail-closed security defaults, `super doctor` operability, and a versioned REST API / plugin C ABI — with `cargo audit` clean on the release branch. The free 90-day Super Pro trial continues unchanged.

### Security

- Updated `rustls` to 0.23.45 (RUSTSEC-2026-0285, TLS 1.3 handshake message validation).

### Fixed

- **`super stop` on a cron program now holds the schedule — across daemon restarts.** Two defects compounded: the cron tick path never checked the held-stopped flag, so a manually stopped cron program was respawned by the next one-second firing; and the held-stopped mark was in-memory only, so any daemon restart resurrected previously stopped programs. The tick now gates firing admission (and queued firings) on the flag, the flag persists in the snapshot (legacy-format snapshots still load), and every stop/start path — single, group, batch, and the two-phase restart — flushes the state to disk immediately. `super start` clears the hold and resumes the schedule.
- **No known panic paths remain outside tests.** Remaining startup `expect`s are gone: signal-handler installation failures (SIGTERM/SIGINT) surface as a startup error instead of panicking inside the shutdown future, an empty `[server].auth_secret` bails with a clear message, health-probe HTTP client init failures fail the probe instead of the daemon, and a resource-monitor thread spawn failure aborts bootstrap with a diagnostic. Completes the Stability criterion of the [production-readiness contract](https://github.com/schiplat/super#production-readiness).
- **Installer honors `--no-start` on macOS.** The launchd path bootstrapped the job before looking at the flag, and `RunAtLoad` + `KeepAlive` started superd immediately despite the message claiming otherwise. The daemon plist is now only written; superd starts at the next login/boot, matching the systemd enable-only path and the documented flag semantics.
- **Installer runs on a pristine FreeBSD base system.** Downloads fall back from `curl` to base `fetch(1)`, and checksum verification accepts base `sha256 -q` alongside `sha256sum`/`shasum`; missing-tool errors name the accepted alternatives. The install smoke also passes its fake `service` command through the documented `SUPER_INSTALL_SMOKE_SERVICE_CMD` variable (it previously set a name the installer never read) and asserts that `--no-start` never registers the launchd job.

## [1.6.0] - 2026-09-14

### Added

- **Program provenance labels (`source`).** Every program now carries a `source` label recording the write path that last created or updated it: `cli:add`, `cli:update`, `stack:<file>` (`super apply`), `include:<file>` (`[include]` stacks at boot/reload), `import:<format>` (`super import supervisor`), or any caller-supplied value on direct API use. Shown in the program detail view — `super info` (`Source:` line) and the program detail API (`config.source`); it is intentionally not part of the list summary. Empty string clears, omit leaves unchanged (max 128 chars, no control characters). Makes "where did this program come from?" answerable during migrations and audits.
- **`super import supervisor <file>` — import an existing `supervisord.conf` as a Super stack.** Parses INI (comments, line continuations), follows `[include] files=` (glob + cycle detection), expands `%(ENV_…)`/`%(here)s`/`%(program_name)s`, and maps the shared field vocabulary (`command` args, `autorestart`, `stopwaitsecs`, `priority`, `numprocs` + `%(process_num)02d` templates, `redirect_stderr`, …). Everything that cannot map faithfully is reported as a structured warning (rotation-related keys collapse into one warning per program). Safety: imports never prune, `--no-start` imports everything stopped, `--dry-run` and `--emit-toml <file|-|>` work without a daemon. **Name collisions are a three-way choice** via `--on-collision skip|rename|override`: `skip` (default) leaves existing programs untouched, `rename` imports side by side under `{name}-{suffix}` (random hex or `--collision-suffix <text>`, unique against daemon and batch, old→new mapping shown in plan and report — the gray-release path), `override` updates in place behind a typed confirmation (`--yes` alone never escalates). The interactive prompt (`[y/r/o/N]`) offers the same choice when no flag is given. Apply re-checks names after confirmation to avoid mid-prompt races. See [Import tool](/docs/04-production-scenarios/migrations/vs-supervisor/#import-tool-super-import-supervisor) and the [CLI reference](/docs/06-internals/cli-reference/#import). A PM2 `ecosystem.config.js` converter remains **deferred** (manual mapping on the [PM2 migration page](/docs/04-production-scenarios/migrations/vs-pm2/#import-tool-status)).

### Security

- **Constant-time Bearer compare** for OSS `auth_secret` and the security plugin token path.
- **Corrupt `tokens.json` refuses to start** (fail-closed) with recovery steps in the [FAQ](/docs/06-internals/faq/).
- **`/metrics` requires Bearer** when API auth is enabled (no longer scrape-exempt).
- **Dashboard session**: profile/token mismatch logs out instead of showing a fallback identity.
- **Startup warning** when `conf/super.toml` is world-readable and contains `auth_secret`.

### Notes

- Workspace **1.6.0**; pair with commercial plugin packages `super-plugins-1.6.0-…`.

---

## [1.5.7] - 2026-09-12

### Changed

- **Dashboard shell is embedded in OSS `superd`.** Process overview, logs, stack editor, and related shell pages no longer require the `ui` plugin. The subscription **`ui`** plugin now delivers **Pro extensions** only (Access Tokens UI, Notification Settings including inhibition rules and delivery history, process hot-reload, and matching nav entries). See [Dashboard](/docs/02-essentials/web-ui/) and the [feature matrix](/docs/07-editions/feature-matrix/).
- **Dashboard slot contract tests in OSS CI.** `dashboard` runs `npm test` (vitest) before the production build; `tests/slots.spec.ts` guards slot names, `context.process` fields, and mount-site `:context` shapes. Do not skip or weaken these tests without understanding the plugin UI contract (`ui-bridge.d.ts`).
- **OSS core auth is `auth_secret`-only under `[server]`.** Non-empty `[server].auth_secret` enables the single admin Bearer. Non-loopback TCP without a secret (and without the `security` plugin) **refuses to start**. Top-level `auth_secret` keys are **rejected** (no compatibility). No `data/auth.key`, no `auth_required` / `allow_insecure_public_bind` knobs. Docker OSS image ships a placeholder under `[server]` (change before public exposure). See [Authentication](/docs/02-essentials/authentication/).

### Fixed

- **Dashboard footer** shows Community vs Licensed from runtime `edition` (OSS no longer always says Licensed).
- **Pro UI stylesheet load order:** plugin `ui.css` is inserted before the shell CSS so shared utilities like `.hidden` cannot override host `md:flex` and collapse the desktop nav.

### Notes

- Workspace **1.5.7**; pair with commercial plugin packages `super-plugins-1.5.7-…`.

---

## [1.5.6] - 2026-09-07

### Fixed

- **Batch restart honors dependency order**: `super restart @group` / `restart all` (and any multi-target restart) now run as one coordinated two-phase cycle — all targets stop in reverse dependency order, the daemon waits for them to exit, then all targets start in dependency order. Previously each target restarted independently, so a dependent (e.g. an edge proxy) could come back before its dependency was healthy and park in `Waiting` mid-operation. Group `start`/`stop` follow the same ordering; `priority` breaks ties. Single-name `restart` keeps its stop-then-start semantics. See [Ordered group operations](/docs/03-orchestration/dependencies/#ordered-group-operations).
- **Dependency cycles are rejected up front**: configurations that would close a `depends_on` cycle (including one formed incrementally across separate updates) are refused at submit time with the cycle members listed, instead of leaving both services stuck in `Waiting` at runtime.
- **Flapping no longer fires on dependency waits**: start attempts that stop at the `depends_on` gate do not count toward flapping; only real spawn attempts do.
- **Held-stopped dependencies stay stopped**: a program stopped with `super stop` is not revived by a dependent's auto-start path.
- **`start_period_secs` is a grace window**: probes run immediately after start; failures inside the window do not count toward `max_failures`, and the first success ends the grace early.

### Changed

- Positioning and docs: edge / cloud-edge focus (no IoT claim); extension docs corrected for real hook call sites (`before_stop` reserved, `after_stop` on exit + remove, `after_start` fail-secure).
- Roadmap: AI-agent infrastructure under P1; `delay_secs` and `before_stop` wire-or-remove under P2; P0 import work sequenced behind a `StackFormat` parser layer.

### Notes

- Workspace **1.5.6**; pair with commercial plugin packages `super-plugins-1.5.6-…`.

---

## [1.5.5] - 2026-09-05

### Changed

- **`/go/pro/`**: primary CTA is **Request a free 90-day trial** → [Portal claim](https://platform.ddl.sconts.com/portal/claim?product=super-pro&plan=first-trials-001); Afdian checkout is the optional **¥10 / month** open-source sponsorship only (no Pro plugins/key).
- **Pro beta trial** lengthened from 1 month to **90 days** (Portal claim + public docs). Purchased annual keys keep the 365-day term.
- **License upgrade / renew links** (`LICENSE_UPGRADE_URL`, Dashboard renew CTA fallback) now point to [Get Super Pro](https://super.docs.sconts.com/go/pro/) instead of the feature matrix (matrix remains for edition comparison).
- **Feature matrix** docs link to [Get Super Pro](/go/pro/) for purchase / renew / trial.
- **Docker Hub publish**: after a successful Release, native `linux/amd64` + `linux/arm64` runners pack prebuilt Release binaries via `Dockerfile.pack` (no in-image `cargo build`, no QEMU) and merge a multi-arch manifest. Local `make docker` still builds from source.
- **Get Super Pro** documents the [Super Pro Portal](https://platform.ddl.sconts.com/portal/login) for existing subscribers.
- CI path-filters jobs by changed paths; docs-only pushes skip OSS CI (deploy-docs only); install-smoke is manual; Release is tag-only.

### Notes

- Workspace **1.5.5**; pair with commercial plugin packages `super-plugins-1.5.5-…`.

---

## [1.5.4] - 2026-09-04

### Changed

- **OTA timeouts are per-program `artifact` fields**: `artifact.download_timeout` (default **60**s; was `[server].download_timeout` / briefly `[ota]`) and `artifact.verify_timeout` (default **60**s; was `[server].ota_verify_timeout` / briefly `[ota]`). Configure them on the program stack entry, update payload, dashboard, or CLI (`--artifact-download-timeout` / `--artifact-verify-timeout`) — not in `super.toml`. No compatibility shim. `0` disables each timeout (`download_timeout` still keeps a 10s connect timeout).

### Notes

- Workspace **1.5.4**; pair with commercial plugin packages `super-plugins-1.5.4-…`.

---

## [1.5.3] - 2026-09-04

### Added

- **OTA `artifact.extract`**: download `.tar.gz` / `.tgz` / `.tar` / `.zip`, verify SHA256 of the archive, safely unpack, and stage a single payload binary to `destination`.
- **OTA `artifact.restart_policy`**: `immediate` (default), `manual` (commit without restart), and `signal` / `signal:<hup|int|term|quit|usr1|usr2>` (in-place notify; bare `signal` ≡ `signal:hup`). Dashboard hot-reload option defaults to `signal:hup`. CLI: `--artifact-restart-policy`.
- **OTA `signal*` requires health probe**: `restart_policy=signal*` is rejected unless the program has an enabled `health_check` (create/update/stack). Dashboard Create/Edit auto-enables Health Check and blocks submit without it. Startup and `super check` warn on legacy snapshot configs that still lack a probe; `exec true` / `:` / `/bin/true` / `/usr/bin/true` is accepted but warned as ineffective for hot-reload verify.
- **OTA verify without health probe**: when no live `health_check` is configured (non-signal policies), commit waits for `startsecs` (min 1s) so crash-on-start cannot race the synthetic Healthy signal; the verify timeout is auto-extended if shorter than that dwell.
- **`tools/scripts/ota-e2e.py`**: repeatable OTA end-to-end harness (isolated `SUPER_ROOT`, covers commit/rollback/extract/policies/WAL recovery).

### Changed

- **Repo layout**: packaging assets live under `packaging/docker/` (was `dockerbuild/`) and `packaging/contrib/` (was `contrib/`); demo instance under `examples/demo/` (was `example/`); `tools/benchmark/` and `tools/scripts/` hold the peer bench suite and install/OTA smoke helpers. Docs site `CNAME` is under `docs/static/`. Release tarballs still ship `contrib/` at the package root for `install.sh`.
- **Docker Hub image**: official image namespace is **`schiplat/super`** (was briefly published as `containerpi/super`).

### Notes

- Workspace **1.5.3**; pair with commercial plugin packages `super-plugins-1.5.3-…`.

---

## [1.5.2] - 2026-09-03

### Added

- **Out-of-box `install.sh`**: creates a minimal `SUPER_ROOT` (`/opt/super` or `~/.super`), wires login env (`SUPER_ROOT` + `PATH`), and enables an OS service with boot start — **systemd** (Linux), **launchd** (macOS), **rc.d** (FreeBSD). Flags: `--root`, `--user` / `--system`, `--no-service`, `--no-start`, `--no-init`, `--base-url` (local/CI smoke). Release tarballs ship `contrib/` templates (default `super.toml`, unit files). Prefer the release asset one-liner: `curl -fsSL https://github.com/schiplat/super/releases/latest/download/install.sh | sh`.

### Changed

- Docs terminology: the licensed browser UI is consistently called **Dashboard** (still provided by the **`ui` plugin**). Path `/docs/02-essentials/web-ui/` is unchanged (aliases retained).

### Fixed

- **`super check` / `super doctor`** now resolve `$SUPER_ROOT/conf/super.toml` (and `$SUPER_ROOT/super.toml`) before cwd/`/etc` probes, matching `install.sh` layouts.

### Notes

- Workspace **1.5.2**; pair with commercial plugin packages `super-plugins-1.5.2-…`.

---

## [1.5.1] - 2026-09-02

### Added

- **`SUPER_HOSTNAME`**: override the hostname used in managed-child / hook env, system stats, and webhook source footers when the OS hostname is not meaningful (containers / K8s).
- **Host disk partitions** on `GET /api/v1/system/stats` (`disks[]` via sysinfo).
- Plugin HTTP host now forwards **path + query string** to plugins (enables filtered delivery-history APIs).

### Changed

- Hostname resolution is centralized (`common::resolve_hostname`): `SUPER_HOSTNAME` → OS hostname → `unknown`.

### Notes

- Workspace **1.5.1**; pair with commercial plugin packages `super-plugins-1.5.1-…` (notify delivery history UI/API lives in the subscription plugins).

---

## [1.5.0] - 2026-09-02

### Added

- **SQLite-backed event history** (OSS): lifecycle events are now persisted to a SQLite database (`[storage] events_file`, default `data/events.db`, WAL mode) instead of `data/events.json`. **All** events are recorded — not just anomalies — including program crashes, exits, recoveries, health restarts, cron runs, queue drops, and daemon startup/shutdown. Retention defaults to **30 days** via `[storage] events_keep_days` (pruned once per day); set `0` to keep everything.
- **Event filtering & statistics**: `super events` gains `--from` / `--to` (time window), `--type`, `--exit-code`, and `--q` (free-text) filters, plus `--stats` for retention statistics. New API endpoints: `GET /api/v1/events` (global query with optional `program_id`) and `GET /api/v1/events/stats`. `GET /api/v1/programs/{id}/events` accepts the same filter query params.
- **Millisecond timestamps**: every event records `ts_ms` (Unix milliseconds) alongside `ts` (seconds) for precise, stable ordering of high-frequency events.
- **Cron run events**: `cron_started`, `cron_exit` (with `duration_secs` run duration and exit code), and `cron_spawn_failed` are recorded per firing; `super events <name> --type cron_exit` audits all runs.
- **Configurable event database path**: `[storage] events_file` (default `./data/events.db`) sets where event history lives; relative paths resolve under `SUPER_ROOT`.

### Changed

- Event history is written by a background batch writer (dedicated task draining a queue into SQLite transaction batches) — event persistence never blocks the manager actor loop.
- The event database is tuned for high-throughput workloads: batched transactional inserts, indexes aligned with the `(ts_ms, id)` sort key, and WAL PRAGMA settings (64 MiB page cache, memory temp tables, capped WAL growth) are applied automatically.
- Removed the per-program 100-event cap and the legacy `data/events.json` store.

### Fixed

- Storage paths (`log_dir`, `data_file`, `events_file`, pidfile) now resolve relative to `SUPER_ROOT` instead of the process working directory, preventing stray log/data files when `superd` is started from another cwd.

### Notes

- Workspace **1.5.0**; pair with commercial plugin packages `super-plugins-1.5.0-…`.

---

## [1.4.0] - 2026-08-31

### Breaking

- `resource_limits.memory_limit` is now in **MB** (binary, `1 MB = 1024² bytes`) instead of bytes, and `resource_limits.cpu_quota` is now in **cores** (`1.0` = one full core) instead of percent. Old configs written in bytes/percent are **not** auto-converted — update them for the new semantics. Event payloads (`usage_bytes`, `limit_bytes`, `anon_bytes`) keep byte precision. CLI flags `--memory <MB>` / `--cpu <cores>` match.
- Plugin ABI `PLUGIN_API_VERSION` bumped to `2`: `super_plugin_v1.init` now receives a `SuperPluginHostV1` callback table (plugins can emit `SystemEvent`s into superd's pipeline). Third-party plugins built for API v1 must be rebuilt.

### Added

- **Three-tier memory warning & visibility** (licensed `isolation` plugin, Linux): `memory_pressure` pre-kill warning (Tier 1) when anonymous memory crosses `memory_warn_percent` / `memory_warn_headroom`; optional `memory_high` kernel soft limit (Tier 2, `memory.high` throttling); `memory_oom_kill` post-kill confirmation (Tier 3) that distinguishes a cgroup OOM kill from a manual `kill -9`.
- Plugin → host event bridge: the `isolation` plugin emits `memory_pressure` / `memory_oom_kill` through the same event pipeline as lifecycle events (event history, OSS event hooks, licensed notifications).
- **Readiness-aware reload**: `super reload --wait [--timeout]` (and `POST /api/v1/system/reload?wait=&timeout=`) waits for every affected program to pass its health checks before reporting success, and exits non-zero if any program is not ready in time. `super start`/`restart` also gain `--wait-healthy` (wait for `Healthy` rather than just `Running`).
- **Batch operation safety**: `super start|stop|restart|remove|signal` on `@group` / `all` targets print the list of affected programs and ask for confirmation before proceeding. Global `--yes`/`-y` skips the prompt for scripts, and `--dry-run` prints the preview list and exits without executing anything. Single-target operations never prompt.
- **Cron scheduling policies** (OSS): per-program `on_overlap` (`skip` / `queue` / `kill`), `catchup` (`skip` / `latest` / `all`), and `jitter_sec` (random delay in seconds before each trigger). `on_overlap=skip` is the default and preserves the previous no-concurrency guarantee; `queue` starts the queued run as soon as the current instance exits; `kill` terminates the running instance before starting the new run. `catchup` controls backfilling slots missed while the daemon was down (`all` caps at 10 backfilled runs), and `jitter_sec` spreads simultaneous schedule boundaries (e.g. many jobs at `0 2 * * * *`) to avoid a thundering herd. Exposed via stack JSON fields and `super add`/`update` flags (`--on-overlap`, `--catchup`, `--jitter`).
- **Cron concurrency & bounded queue** (OSS): `max_concurrent` (default `1`, up to `64`) lets a scheduled task run up to N overlapping instances, with `on_overlap` applied only when every slot is taken. `max_queued` (default `100`, up to `10000`) bounds the queue behind a full concurrency limit; firings beyond the cap are dropped and recorded as `queue_full` events on the program's event history (`super events`). New flags `--max-concurrent` / `--max-queued` for `super add`/`update`.
- **Health check tuning & auto-restart** (OSS): health probes gain `interval_secs`, `timeout_secs`, `start_period_secs`, and `max_failures`. After `max_failures` consecutive failures (default `3`, `0` disables) the daemon restarts the program automatically and emits a `health_restart` event; the restart counter resets as soon as the process reports healthy again, and after `retry_limit` health restarts the program goes Fatal instead of restarting forever. `start_period_secs` gives slow-starting services a grace period before the first probe.
- **OTA verification window**: new `[server] ota_verify_timeout` (default `60`, `0` disables). After an OTA update restarts a program, the new version must pass its health checks within the window; on timeout the daemon automatically rolls back to the previous version (file rollback → WAL recovery → old version restarted), so a bad artifact cannot leave the service down.
- **Unix socket transport**: `[server] socket = "run/superd.sock"` exposes the API on a Unix domain socket with owner-only permissions by default (`socket_mode = "0600"`; `"0660"` / `"0640"` grant group access, world-writable modes are refused). `socket_only = true` disables the TCP listener entirely — zero network exposure for local-only management. The CLI connects via `super --server unix:///path/to/superd.sock` (REST and `super logs --follow` WebSocket both ride the socket); when neither `--server` nor a persisted `~/.super/cli.json` endpoint is given, the CLI auto-discovers `$SUPER_ROOT/run/superd.sock` (a real socket file) and prefers it over TCP, falling back to the default `http://127.0.0.1:9002`. superd refuses to start on a path that is a symlink, a non-socket file, or a socket held by another live process; stale sockets are cleaned up on restart.
- **TOML stack files**: declarative stacks (`super apply`, `[include]` globs) are now **TOML by default** — `.toml` or no extension is parsed with the TOML parser, with comments and inline tables; legacy `.json` stacks keep working and can be mixed in the same glob. Format is picked by file extension. Parse errors report `path:line:col:` like JSON. See [Declarative Stacks](/docs/04-production-scenarios/delivery/declarative-stack).

### Changed

- `super update` hot-updates `memory_warn_percent`, `memory_warn_headroom`, and `memory_high` on running programs alongside `memory_limit` / `cpu_quota`.
- Dashboard create/edit forms expose the three new memory fields; process detail shows MB/cores units.
- Program event history raised from 50 to **100 events per program** (oldest dropped); every record carries a Unix `ts` timestamp (docs now state it explicitly).
- Captured child `stdout`/`stderr` lines are now prefixed with a timestamp by default: `[YYYY-MM-DD HH:MM:SS]` (daemon's local time). New `[child_logging] timestamp = "local" | "utc" | "none"` controls the prefix (`none` restores the previous raw format). The WebSocket log stream still carries the raw, un-prefixed line.
- CLI subcommand aliases: `super list` → `ls`, `super logs` → `log`, `super restart` → `rs` (alongside the existing `super remove` → `rm`).
- `[include]` and examples now use TOML stack files by default (`conf/conf.d/*.toml`); the example instance ships `conf.d/extra-services.toml` plus a full `resource/stack_all.toml`. JSON stacks remain supported everywhere stack files are read.
- `super export` gains `--format toml|json` and now **defaults to TOML** (the default stack format); TOML output round-trips cleanly back into `super apply` / `[include]`, emitting nested tables for tagged values such as `health_check`. Pass `--format json` for the legacy JSON shape.
- `PUT /api/v1/stack` now accepts a **TOML body** (`Content-Type: application/toml`, `text/toml`), so curl / GitOps pipelines can upload `stack.toml` directly; JSON bodies remain the default.

### Fixed

- Managed children no longer inherit superd's `oom_score_adj=-1000`: the kernel can now actually OOM-kill a program that exceeds `memory_limit` (previously the hard cap turned into a livelock). The daemon's own OOM protection is unchanged.
- `memory_pressure` now fires immediately on the first threshold crossing (cooldown no longer swallows the first warning).
- `memory_oom_kill` is no longer lost when the cgroup is torn down right after the process exits (`after_stop` does a final synchronous `oom_kill` counter check).
- `super-pro` build no longer warns about a missing legacy `super/common/keys/public.key` when named `*.public.key` verifying keys are present.

### Notes

- Workspace **1.4.0**; pair with commercial plugin packages `super-plugins-1.4.0-…`.
- **Evaluated, not implemented**: secrets passed via `-e KEY=VAL` (and `env_file` values at spawn time) reach the child through `execve` env and so are visible in `/proc/<pid>/environ` to same-UID processes; existing masking only covers API/CLI display. This matches the posture of other process managers (PM2 keeps env plaintext in `dump.pm2`; supervisor in its config). A privileged-channel injection (memfd / fd or a credentials directory, opt-in per program) is deferred as a future hardening direction — see `SECURITY.md` "Known limitation".

---

## [1.3.3] - 2026-08-31

### Added
- **OSS webhook event hooks**: `[[event_hooks]]` with `type = "webhook"` posts `SystemEvent` JSON (HMAC-SHA256 signed) to external URLs without any licensed plugin. `type = "command"` hooks also capture the program `signal`.
- **Event history**: program lifecycle events are persisted to `data/events.json`; the new `super events` CLI shows recent events (`--tail`, `--program`, `--json`).
- Cron jobs are exempt from flapping detection — short-interval schedules no longer flip to `Fatal` / disable `autostart`.

### Changed
- `depends_on` now **starts** non-running dependencies automatically (cycle-safe; waiting/restarting/crashed deps are not forced).
- `super remove` is the primary command name; `rm` remains a clap alias. CLI help and docs updated throughout.
- `super signal --sig` help now lists `quit` (server already supported it); API reference batch `Signal` payload aligned.
- Config docs aligned with code: `super.toml` lookup paths, health-check interval (fixed 5s), and isolation plugin log wording.
- Pro beta trial shortened from 1 year to **1 month** (GitHub Issue template + docs); purchased annual keys keep the 365-day term.

### Fixed
- `super token list` no longer fails on deserialization — the CLI now expects the API's `AuthTokenInfo` shape (no `token_hash`).
- Batch-action confirmation prompt (`super stop/start/restart/remove/signal all` and `@group`) now shows the real target count.

### Notes
- Workspace **1.3.3**; pair with commercial plugin packages `super-plugins-1.3.3-…`.

---

## [1.3.2] - 2026-08-29

### Added
- `super keyring` lists license verifying key ids embedded in the CLI binary; `super doctor` prints the same summary line.
- `[license].strict` and deployment-intent detection: invalid keys refuse startup when `strict = true`, plugin libraries are present, `auth_secret` is set, or bind is non-loopback; otherwise OSS degrade with warnings (`SUPER_LICENSE_STRICT` env override).

### Changed
- Create / update program (HTTP, CLI `add`/`update`, dashboard, stack apply) run a shared structural check. Failures return **400** with a `message` that names the field (`command:`, `health_check.url:`), the program or `services[i] (name=…)`, and for TOML/JSON syntax / unknown keys `path:line:col:` (TOML) or `JSON line N column M`. `super check` reports include problems as `path:line:col:` or `path: services[i] (name=…): field:`.
- `super check` reports invalid license as an error when strict or licensed deployment signals apply.
- License verification requires a `kid` claim on every license; the legacy `v1` kid and compile-time fallback are removed. Signing key ids use `k_<8hex>` (derived from the Ed25519 public key). Re-issue licenses from your vendor if verification fails with “missing signing key id”.
- Docs: [Troubleshooting license verification](/docs/02-essentials/authentication#troubleshooting-license-verification) — suggested `super check`, `super doctor`, and `super keyring` for self-service diagnosis.

### Notes
- Workspace **1.3.2**; pair with commercial plugin packages `super-plugins-1.3.2-…`.

---

## [1.3.1] - 2026-08-27

### Added
- `CODE_OF_CONDUCT.md` (Contributor Covenant).

### Changed
- **Public beta** messaging aligned across README, docs, and GitHub issue templates.
- CI: `cargo fmt --check`, **macOS** test matrix, `benchmark/` workspace build.
- Docker Hub publishes **`linux/amd64`** and **`linux/arm64`** again; docs use loopback port mapping.
- Document minimum **Rust 1.85+**; workspace `rust-version = "1.85"`.
- License help links point to the [feature matrix](https://super.docs.sconts.com/docs/07-editions/feature-matrix/) and [Pro trial](https://super.docs.sconts.com/go/pro/).
- Remove unsupported `[webhook]` from `super.toml` (use `[[event_hooks]]` or `conf/notify.toml`).
- Invalid license: prominent startup warnings; improved `super doctor` triage.
- `/go/pro/` license examples updated for the **1.3.x** release line.

### Fixed
- `h2` and `lru` RustSec advisories via dependency updates.
- `/go/pro/` checkout CTA uses configured purchase URL.

### Notes
- Workspace **1.3.1**; pair with commercial plugin packages `super-plugins-1.3.1-…`.

---

## [1.3.0] - 2026-08-04

### Fixed
- Release CI Manager keyring fetch: require explicit env (no defaults); harden HTTP/JSON errors; **upsert** verifying keys without deleting existing `common/keys/*.public.key` (hand-curated git keys + Release-time Manager ring).

### Notes
- Workspace 1.3.0; pair with commercial plugin packages `super-plugins-1.3.0-…`.
- Git `common/keys/` stays hand-curated; `fetch-verifying-keys.sh` runs in Release CI only (not routinely committed).

---

## [1.2.5] - 2026-07-26

### Added
- `superd --daemon` / `[server] daemon` (Unix): optional self-daemonize with pidfile (`run/superd.pid` by default, overridable via `[server] pidfile` / `--pidfile`). Refuses to start under systemd or as PID 1. `super doctor` reports conflicts and stale pidfiles. Keep foreground under systemd (`superd --foreground`).

### Notes
- Pair OSS `1.2.5` with matching commercial plugin packages (`super-plugins-1.2.5-…`).

---

## [1.2.4] - 2026-07-26

### Changed
- License docs/API wording: version span → **version scope**.
- [Dashboard](/docs/02-essentials/web-ui/): tour screenshots refreshed (notify/stack, program config).

### Notes
- Pair OSS `1.2.4` with matching commercial plugin packages (`super-plugins-1.2.4-…`).

---

## [1.2.3] - 2026-07-25

### Changed
- [Dashboard](/docs/02-essentials/web-ui/): dashboard tour screenshots refreshed (overview, program detail/logs, inhibition rules).

### Notes
- Pair OSS `1.2.3` with matching commercial plugin packages (`super-plugins-1.2.3-…`).

---

## [1.2.2] - 2026-07-25

### Added
- Notification storm suppression docs and dashboard UX: Webhooks + Inhibition (When → Mute targets → For), Delivery Strategy defaults.
- OSS `/` notice page points to [Get Super Pro](https://super.docs.sconts.com/go/pro/).

### Changed
- Public docs homepage redesigned (wide layout) for all languages (en, zh-cn, ja, es, ru).
- [Get Super Pro](/go/pro/): license version coverage (issued line → free newer minors → renew) plus Terms alignment.
- Dashboard Notification Settings tabs renamed to **Webhooks** / **Inhibition rules**.

### Notes
- Pair OSS `1.2.2` with matching commercial plugin packages (`super-plugins-1.2.2-…`).

---

## [1.2.1] - 2026-07-14

### Added
- Docs CI: offline HTML link check (site-relative crawl) after Hugo build.
- Licensed-mode startup checks: deployments with a subscription key require the `security` plugin and `auth_secret` (hard-fail).

### Changed
- Public docs messaging aligned with a **single subscription plan**; documentation URLs use `https://super.docs.sconts.com/`.
- Removed public “pre-release / not for customer delivery” banners for the licensed plugin model.
- Docker Hub image CI publishes **`linux/amd64` only** (arm64 manifest removed from the publish workflow).
- Open-source edition license is **MIT** (historically GPL-3.0).

### Security

- Stricter defaults for network exposure and configuration validation in OSS deployments.
- Improved validation for user-supplied paths and outbound fetch URLs.
- Reduced sensitive data exposure in API and export responses.

### Notes
- Subscription plugin archives remain vendor-delivered (not built from this OSS repository). Pair OSS `1.2.1` with matching commercial plugin packages.

---

## [1.2.0] - 2026-07-10

> Runtime plugin architecture merged. Linux cgroup isolation QA (aarch64) signed off.

### Added
- **Runtime plugin host** — `superd` discovers `plugins/*.{so,dylib}`, verifies the signed license key, and dlopens authorized plugins.
- **HTTP plugin ABI** — generic `attach_http_plugins()` in OSS core; plugins register routes and auth middleware without linking `super-core`.
- **Lifecycle plugin ABI** — `on_event`, `after_stop`, metrics, and manager hooks via `ExtensionStack`.
- **`[license].key` in `conf/super.toml`** — replaces legacy `license.key` file; `SUPER_LICENSE` env override supported.
- **`auth_secret`** typed in OSS config (historical note: early docs listed it under `ServerConfig` as a root field; it later moved to **`[server].auth_secret`**). Enforced for licensed `security` plugin startup / bootstrap.
- **Unified CLI** — `login` / `token` subcommands in OSS `super` when `security` plugin is active.
- **`common::plugin_async`** — shared worker for cdylib async boundaries.

### Changed
- Commercial capabilities ship as **plugins + license**, not a separate `superd-premium` binary.
- **Cron scheduled tasks** remain in OSS `superd` (not plugin-gated).

### Notes
- Plugin libraries ship with subscription delivery; they are not built from this OSS repository.
- **Web dashboard** ships as an optional UI plugin with embedded static assets; OSS `superd` has no built-in Dashboard.
- Linux **cgroup isolation** signed off on aarch64 (2026-07-14).

---

## [1.1.9] - 2026-07-08

### Added
- GitHub Releases **multi-platform binaries** (Linux amd64/arm64, macOS Intel/ARM, FreeBSD) with README archives and `SHA256SUMS`.
- Docker image **multi-arch** publish (`linux/amd64`, `linux/arm64`).
- `gh-pages` branch README (auto-deployed with documentation).

### Changed
- Docker image: **Debian 13 (trixie)** build stages and **distroless `cc-debian13`** runtime.
- Release CI uses native `ubuntu-24.04-arm` for Linux ARM64 builds.

### Notes
- **Windows** pre-built binaries are not published; use Docker or build on Unix-like systems.

### Fixed
- FreeBSD release packaging (version passed into VM).
- CLI `check.rs` explicit `Vec<String>` types.

---

## [1.1.8] - 2026-07-07

### Added
- Official Docker image **`schiplat/super`** with default config under `packaging/docker/conf/` (historically `dockerbuild/conf/`).
- GitHub Actions workflow to build and push the Docker image.
- Documentation homepage with OSS capabilities, licensed plugin features, and API example.

### Changed
- Docker image published on Docker Hub as `schiplat/super`.
- Installation docs, README, and `make docker` target for `packaging/docker/Dockerfile` (historically `dockerbuild/Dockerfile`).

### Fixed
- Dashboard `ProcessList.vue` syntax error breaking `vue-tsc` build.
- Doc screenshot paths for GitHub Pages (`/super/images/...`).

---

## [1.1.7] - 2026-07-07

### Added
- Event hooks — run scripts on [system events](/docs/03-orchestration/events/types).
- `post_stop` lifecycle hook.
- Supervisor-compatible fields: `stopsecs`, `priority`, log file paths, `autorestart` / `exitcodes` / `startsecs`.
- Historical logs API and `super logs --tail`.
- OTA updates via API and `super update --artifact-*`.
- System stats API and dashboard metrics panel.

### Changed
- OSS API no longer uses `auth_secret`; bind to `127.0.0.1` or use a firewall for exposure control.
- Documentation updates across config, API, and feature matrix.

> **Historical (1.1.7):** later releases restored optional OSS `auth_secret` and refuse non-loopback binds without it — today the key lives under **`[server]`** (see [Authentication](/docs/02-essentials/authentication/) and Unreleased notes above).

### Fixed
- Historical logs API now reads from the correct log directory when `[storage]` is omitted.
