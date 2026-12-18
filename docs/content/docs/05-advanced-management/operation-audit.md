---
title: "Operation Audit"
weight: 4
description: "Tamper-evident audit stream of who did what and when — API mutations, sensitive reads, authentication outcomes, system events, alerts, and how to query, export, and verify it."
---

Operation auditing is **built into `superd` in every edition**: the core writes a structured, hash-chained audit stream directly — no plugin or license is required. Authentication events (SSO sign-ins, denied identities, sessions) are also stored in `data/auth.db` for the SSO settings page, and every such event is mirrored into the audit stream as `auth.*`.

### Audit Logging

Super records:

* **Every authenticated API mutation** (any non-GET request) as `http.request` — who, from where, what path, what status.
* **Sensitive reads** (`GET`) — reading tokens, SSO configuration, sessions, the SSO audit trail, the current stack, program logs, runtime settings (`/api/v1/settings`), the notify plugin configuration (`/api/v1/system/notify`, which exposes webhook URLs/secrets), or the audit stream itself (`/api/v1/audit*`).
* **Authentication and authorization outcomes** — `auth.failed`, `auth.denied`, `auth.throttled`, `auth.unavailable`.
* **Auth lifecycle events** mirrored from `auth.db` — `auth.login_success`, `auth.login_failure`, `auth.login_denied`, `auth.token_created`, `auth.token_renewed`, `auth.token_revoked`, `auth.token_role_changed`, `auth.auth_secret_disabled`, `auth.config_changed`, `auth.gate_changed`, `auth.secret_rotated`, `auth.session_revoked`, `auth.sessions_revoked_all`, `auth.cli_approved`.
* **Runtime settings changes** — `settings.updated` (Admin `PUT /api/v1/settings`; detail lists each key's old → new value or reset).
* **System lifecycle events** — `system.startup`, `system.shutdown`, `system.process_started`, `system.process_fatal`, `system.process_backoff`, `system.process_recovered`, `system.health_restart`, `system.memory_pressure`, `system.memory_oom_kill`.
* **Security alerts** — `audit.alert` (see [Alerts](#alerts)).

Other ordinary `GET` reads are not operations and are not logged.

## Files and Format

The authoritative stream is **`$SUPER_ROOT/logs/audit.jsonl`** (or `[audit].dir` / `[storage].log_dir`): one JSON object per line, schema 1.

```json
{"schema":1,"ts":"2026-12-16T10:05:23.412+08:00","event":"http.request","outcome":"success","seq":42,"prev_hash":"…","hash":"…","actor":{"id":"…","name":"ci-bot","role":"Operator","credential":"token"},"ip":"192.168.1.50","ua":"super-cli/1.10.1","request_id":"9f1c…","method":"POST","path":"/api/v1/programs/api-server/restart","status":200,"detail":"…"}
```

| Field | Description |
| :--- | :--- |
| `schema` | Record schema version (`1`). |
| `ts` | RFC 3339 timestamp with local offset. |
| `event` | Event name (`http.request`, `auth.*`, `system.*`, `settings.updated`, `audit.alert`). |
| `outcome` | `success`, `failure`, `denied`, `warning`, `error`, or `info`. |
| `seq` / `prev_hash` / `hash` | Hash-chain fields — see [Integrity](#integrity). |
| `hmac` | Present when `[audit].hmac_key` or `hmac_key_file` is configured. |
| `actor` | `{ id, name, role, credential }` — `credential` is `secret` / `sso` / `token` / `local`. Absent when unauthenticated. |
| `ip`, `ua`, `request_id` | Client address, User-Agent (truncated to 256 chars), and the request id (a valid `X-Request-Id` is reused, otherwise generated). |
| `method`, `path`, `status` | HTTP details on `http.request` and pre-handler `auth.*` records. |
| `detail`, `sub`, `email`, `program`, `rule`, `severity` | Event-specific context, omitted when absent. |

**Legacy mirror.** For one release, `superd` also appends the historical text format to **`logs/audit.log`** for non-GET HTTP requests and system events, so existing tailers keep working:

```text
[2026-12-16 10:05:23] IP=192.168.1.50 User=[ci-bot (Operator)] Action=POST Path=/api/v1/programs/api-server/restart Status=200
```

`audit.jsonl` is authoritative; `audit.log` carries no authentication/security events and will be removed in a future release.

## Integrity

Every record is chained:

```text
hash = SHA-256(prev_hash + "\n" + canonical_json(record without hash/hmac))
```

`prev_hash` is the previous record's `hash` (genesis is 64 zeros); `seq` increases by one. Editing, deleting, reordering, or truncating the middle of the stream breaks the chain, and verification reports the file, line, sequence, and reason.

Setting an HMAC key adds `hmac = HMAC-SHA256(key, hash)`. Without the key, an attacker who can rewrite the whole file could recompute a plain hash chain; with a key kept outside the daemon host, recomputation is infeasible. Configure via `[audit].hmac_key` or, preferably, `hmac_key_file`.

The chain is **tamper-evident, not tamper-proof**: a local root user can still delete the files or rewrite the tail. For stronger guarantees, ship records off-host (for example with a log shipper, `[[event_hooks]]`, or the notify plugin) and verify copies with `super audit verify`.

On restart the writer recovers the chain from the tail of the active file (skipping a corrupt trailing line and continuing from the last valid record). Pre-upgrade `audit.jsonl` lines without chain fields are left in place; verification reports them as `skipped_legacy` and starts checking from the first chained record.

## Rotation, Retention, and Permissions

* Files are created **owner-only (`0600`)**.
* When `audit.jsonl` reaches `max_file_mb` (default **50 MB**), it is rotated to `audit.jsonl.<UTC timestamp>` (a numeric suffix is added on collision); the chain continues across segments. `audit.log` rotates alongside.
* Rotated segments older than `retention_days` (default **180 days**) are deleted; `0` keeps them forever.
* Security/domain events (`auth.*`, `settings.updated`, `audit.alert`, startup/shutdown) are **critical**: they wait up to 2 seconds for queue space and are `fsync`ed. Other events go through a bounded background queue — best-effort, a full queue drops the line with a stderr notice rather than stalling the API.
* Authentication events in `data/auth.db` are retained for **180 days / 500,000 rows**.

## Configuration

```toml
[audit]
# dir = "logs"                     # override; default = [storage].log_dir
retention_days = 180               # rotated segments kept (0 = forever)
max_file_mb = 50                   # rotate at this size
# hmac_key = "…"                   # keyed chain authentication
# hmac_key_file = "conf/audit.hmac.key"  # takes precedence over hmac_key
alert_failed_logins = 10           # per-IP failures before an alert (0 = off)
alert_failed_logins_window_secs = 300
alert_denied = 20                  # per-IP denials before an alert (0 = off)
alert_denied_window_secs = 300
```

## Query, Export, and Verify

Admin-only API (Viewer/Operator receive `403`, which is itself audited as `auth.denied`):

| Method & path | Description |
| :--- | :--- |
| `GET /api/v1/audit` | Paginated query over all segments, newest first. Returns `{ records, total, limit, offset, has_more }`. |
| `GET /api/v1/audit/export` | NDJSON download of matching records (`x-audit-total` / `x-audit-exported` headers). |
| `GET /api/v1/audit/verify` | Runs the chain verification on the server and returns the report. |

Query parameters: `from` / `to` (Unix seconds), `event` (exact or a prefix ending with `*`, e.g. `auth.*`), `outcome`, `actor` (name substring or exact actor id), `q` (case-insensitive substring of the whole record), `limit` (default 100, max 500), `offset`. Export accepts the same filters with `limit` up to 200,000 (default 50,000).

CLI:

```bash
super audit verify                      # offline; reads [audit] / [storage] from conf/super.toml
super audit verify --dir logs --json    # machine-readable report
super audit export --event "auth.*" --from 2026-12-01 --to 2026-12-16 -o audit.ndjson
super audit export --outcome denied --actor alice --limit 100
```

`super audit verify` works without a running daemon or API credentials: pass `--dir` (and `--hmac-key` / `--hmac-key-file`) or let it resolve the audit directory from the instance root. Without a configured or supplied HMAC key it still verifies the hash chain and reports `HMAC checked: no`. It exits non-zero when verification fails.

Dashboard: **Settings → Audit** lists the stream with filters (event group, outcome, time range, search), pagination, a chain-integrity status bar, an **Export** button, and a detail dialog with the raw record JSON.

## Alerts

Audit-derived security events raise a `SystemEvent::AuditAlert` (event type `audit_alert`) that is written as `audit.alert` **and** dispatched through the regular event pipeline — OSS `[[event_hooks]]` (command or webhook) and, when loaded, the paid `notify` plugin receive it like any other event.

| Rule | Severity | Trigger |
| :--- | :--- | :--- |
| `failed_login_threshold` | `warning` | Per-IP failed/throttled authentications reached `alert_failed_logins` within the window (bucket resets after alerting). |
| `denied_spike` | `warning` | Per-IP `auth.denied` responses reached `alert_denied` within the window. |
| `token_created` / `token_renewed` / `token_revoked` | `info` | Named token lifecycle. |
| `token_role_changed` | `warning` | A token's role was changed. |
| `auth_secret_disabled` | `warning` | The static `auth_secret` was retired. |
| `sso_config_changed` | `warning` | SSO configuration, gate, or client secret changed. |

Example hook configuration:

```toml
[[event_hooks]]
events = ["audit_alert"]
url = "https://siem.internal/api/events"
```

The webhook payload has `data.type = "AuditAlert"` and `data.payload = { rule, severity, summary, detail }`.

Each alert is also mirrored into the event history as an `audit_alert` record (rule id and summary only — no actor, IP, or detail), which feeds the Events page and the Viewer-safe **Overview → Security signals** card (24-hour alert counts grouped as failed logins, denied requests, token changes, and auth/SSO changes). That card is a health signal, not a compliance status; the authoritative full-detail trail remains Admin-only in **Settings → Audit**.

## Deployment Notes

* Keep `audit.jsonl*` on storage you can back up, and ship a copy off-host if the audit trail must survive host compromise.
* Protect `[audit].hmac_key_file` (owner-only) or supply the key to `super audit verify` from a separate secret store.
* `super doctor` audits the permissions of the audit directory, `audit.jsonl*` / `audit.log*` segments, and `[audit].hmac_key_file` alongside the other credential files.
* The built-in chain, retention, and alerts support audit requirements (who/what/when, tamper evidence, retention, export, alerting), but do not by themselves constitute a compliance certification — pair them with your own off-host collection, access control, and backup procedures.
