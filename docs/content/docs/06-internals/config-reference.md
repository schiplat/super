---
title: "Config Reference"
weight: 3
description: "Complete schema for super.toml."
---

## Edition legend

| Mark | Meaning |
| :--- | :--- |
| **💎 Subscription** | Requires valid `[license].key` in `conf/super.toml` and matching authorized plugin libraries. [Authentication](/docs/02-essentials/authentication/) (`auth_secret`, named API tokens, OIDC SSO), RBAC, the operation audit log, and the embedded Dashboard are built in (no 💎). |
| *(no mark)* | Available in OSS (with or without plugins). |

> [!TIP] Free 90-day trial
> Licensed plugins (Super Pro) are available with a **free 90-day trial license** ([Portal claim](https://platform.ddl.sconts.com/portal/claim?product=super-pro&plan=first-trials-001)). See the [feature matrix](/docs/07-editions/feature-matrix/). Day-to-day auth and Dashboard: [Essentials](/docs/02-essentials/). Licensed plugins: [Advanced Management](/docs/05-advanced-management/).

**Licensed-plugin fields in this reference** (quick index):

| Location | Keys / file |
| :--- | :--- |
| `[license]` | `key` 💎 — cryptographically signed subscription token from your vendor |
| `conf/conf.d/*` *(program stacks)* | `services[].resource_limits` (`cpu_quota`, `memory_limit`, `memory_warn_percent`, `memory_warn_headroom`, `memory_high`) 💎 |
| `conf/notify.toml` *(separate file)* | `[[channels]]` 💎 — see [Event Notifications](/docs/05-advanced-management/event-notifications) |

> [!NOTE]
> See [Configuration — OSS security defaults](/docs/02-essentials/configuration#oss-security-defaults-fail-closed) for fail-closed bind, log path confinement, and other defensive defaults.

## Instance layout (`SUPER_ROOT`)

The instance root is resolved from `SUPER_ROOT` first, then the binary's directory layout, then the working directory — see [Environment Variables](/docs/06-internals/environment-variables#super_root).

| Path | Purpose |
| :--- | :--- |
| `conf/super.toml` | Daemon settings (this file) |
| `conf/notify.toml` | Licensed notify plugin config (optional) |
| `data/` | Persisted registry / auth state |
| `data/snapshot.json` | Program registry snapshot (owner-only; restored on start). |
| `data/events.db` | SQLite process event history (+ `-wal` / `-shm` sidecars, kept owner-only). |
| `data/auth.db` | SSO config, sessions, named API tokens (`su_…`), `auth_secret_disabled` (`auth_settings`), auth audit events. |
| `data/auth_secret.generated` | Generated ephemeral admin secret when a placeholder/none is configured (`0600`). |
| `data/settings.json` | Web-managed runtime setting overrides (owner-only, `0600`; created on first save). See [Runtime settings](#runtime-settings-web-managed). |
| `data/branding/` | Custom sidebar logo (`logo.<ext>` + `logo.meta.json`), managed by Settings → Branding. |
| `data/notify_delivery.db` | 💎 Licensed `notify` delivery history (SQLite; path configurable via `delivery_db` in `conf/notify.toml`). |
| `logs/` | Daemon (`app.log`), operation audit (`audit.jsonl`, legacy `audit.log` mirror, rotated `audit.jsonl.*`), and child process logs |
| `run/` | Runtime files; default pidfile `run/superd.pid` when self-daemonizing |
| `plugins/` | Licensed `.so` / `.dylib` libraries |

## `[server]`

Global settings for the daemon.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `auth_secret` | string | — | Admin Bearer secret. **Non-empty enables [authentication](/docs/02-essentials/authentication/).** Required for non-loopback TCP binds unless another auth gate is active (OIDC SSO). Admins may later disable login with it after creating an Admin token (`POST /api/v1/auth/secret/disable`). Top-level `auth_secret` keys are **rejected** (must live here under `[server]`). |
| `host` | string | `127.0.0.1` | Bind address for API and Dashboard. |
| `port` | int | `9002` | Bind port. |
| `shutdown_timeout` | int | `10` | Seconds to wait for SIGTERM before SIGKILL during shutdown. |
| `flapping_window` | int | `60` | Time window (seconds) to detect restart loops. |
| `flapping_threshold` | int | `5` | Max restarts allowed within the window. |
| `enable_docs` | bool | `false` | Enable Swagger UI (`/api/docs`) when the binary is built with the docs feature. |
| `daemon` | bool | `false` | Unix only: self-daemonize after start (like nginx `daemon on`). Keep **`false`** under systemd/Docker (`Type=simple` / PID 1). CLI: `--daemon` / `--foreground` override this. |
| `pidfile` | string | — | Optional pidfile path. Relative paths resolve under `SUPER_ROOT`. When daemonizing and unset, defaults to `run/superd.pid`. Foreground writes a pidfile only when this (or `--pidfile`) is set. CLI: `--pidfile`. |
| `socket` | string | — | Optional Unix socket endpoint for the API, e.g. `socket = "run/superd.sock"`. Relative paths resolve under `SUPER_ROOT`; absolute paths are used as-is. Unix only (macOS/Linux). When set, the daemon listens on **both** TCP and the socket unless `socket_only = true`. The socket file is created with `socket_mode` permissions (default `0600`, owner only) and removed on clean shutdown. |
| `socket_mode` | string | `0600` | Unix socket file permission mode as an octal string (`0600` = owner read/write, `0660` = owner + group, `0640` = owner read/write + group read). **World-writable modes (`0666`) are refused** — a world-writable socket would let any local user drive the control API. |
| `socket_only` | bool | `false` | When `true`, bind **only** the Unix socket and skip the TCP listener entirely (zero network exposure). Requires `socket` to be set. The non-loopback bind check no longer applies because no TCP port is opened. |
| `request_timeout_secs` | int | `30` | Whole-request wall-clock budget for the API in seconds. A request that does not finish in time is answered with `408` (`{"status":"error","message":"request timeout"}`). `0` disables the limit. Plugin HTTP hooks carry their own tighter 10-second budget inside this. Note for control routes (`/stop`, `/system/shutdown`, …): a `408` means the **response** timed out, not that the operation failed — stop/shutdown work continues in the background; re-query status instead of retrying the request. |
| `auth_max_failures` | int | `20` | Failed-authentication throttle: after this many failed auth attempts from one peer IP within `auth_failure_window` seconds, further unauthenticated requests from that IP are answered with `429` for the rest of the window. Keyed by socket peer address; Unix-socket connections are never throttled. A valid credential always authenticates (and clears the counter) even while its IP is locked out. `0` disables. See [Authentication](/docs/02-essentials/authentication/). |
| `auth_failure_window` | int | `60` | Sliding window in seconds for the failed-auth throttle above. |

```toml
# super.toml — [server]
[server]
# Enable API auth (required when binding beyond loopback):
# auth_secret = "your-own-long-random-string"

# Failed-auth throttle (0 disables):
# auth_max_failures = 20
# auth_failure_window = 60

# Optional self-daemonize when not using systemd/Docker:
# daemon = true
# pidfile = "run/superd.pid"   # default when daemonizing

# Optional wall-clock budget for API requests (seconds, 0 = disabled):
# request_timeout_secs = 30

# Optional Unix socket endpoint (default 0600, owner-only):
# socket = "run/superd.sock"
# socket_mode = "0600"   # "0600" | "0640" | "0660" — never world-writable
# socket_only = true     # disable the TCP listener entirely

# CLI: super --server unix:///path/to/superd.sock list
```

## `[license]` — subscription key (Licensed 💎)

Optional section in `conf/super.toml`. When present and valid, `superd` loads the plugins authorized by the key's claims from `plugins/` — currently `notify` and `isolation`. Authentication stays on the built-in core gate; older licenses that also list retired ids (`security`, `ui`) keep working (those grants are no-ops). See [Licensed deployments](/docs/02-essentials/authentication#licensed-deployments).

When a key is present but **does not verify**, behavior depends on deployment signals:

| Condition | Invalid key behavior |
| :--- | :--- |
| Loopback OSS dev (no plugins, no `auth_secret`) | **Degrade** to OSS with stderr/tracing warnings |
| **Licensed intent** (plugins on disk, `auth_secret` set, or non-loopback bind) | **Refuse startup** |
| `[license].strict = true` (or `SUPER_LICENSE_STRICT=1`) | **Refuse startup** always |

The `SUPER_LICENSE` and `SUPER_LICENSE_STRICT` overrides are documented in [Environment Variables](/docs/06-internals/environment-variables#license-licensed-deployments).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `key` 💎 | string | — | Base64-encoded signed subscription key. Obtain from your subscription vendor. Override: `SUPER_LICENSE` env (same format). The key carries its claims and a signing-key certificate; `superd` verifies that chain against the root key embedded in the build. See [Troubleshooting license verification](/docs/02-essentials/authentication#troubleshooting-license-verification). |
| `strict` 💎 | bool | `false` | When `true`, invalid or incompatible keys refuse startup instead of degrading to OSS. Recommended for production licensed deployments. Override: `SUPER_LICENSE_STRICT=1`. |

```toml
# super.toml — [license]
[license]
strict = true
key = "eyJjbGFpbXMiOnsiaXNzdWVkX3RvIjoi..."
```

## `[storage]` / `[logging]` / `[child_logging]`

See [Configuration](/docs/02-essentials/configuration) and [Logging](/docs/02-essentials/logging) for examples. Keys mirror `ServerConfig` in `common/src/config.rs`.

### `[storage]` — data paths & event retention

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `data_file` | path | `./data/snapshot.json` | Runtime program snapshot (`snapshot.json`). See [Snapshot persistence & restore](/docs/04-production-scenarios/delivery/snapshot-and-restore). |
| `log_dir` | path | `./logs` | Daemon + child log directory. |
| `events_file` | path | `./data/events.db` | SQLite event-history database location. Relative paths resolve under `SUPER_ROOT`. |
| `events_keep_days` | int | `30` | Retention window (days) for persisted event history. Events older than this are pruned once per day. `0` keeps everything (unlimited). |

Event history is persisted to SQLite at `events_file` (default `data/events.db`, WAL mode). Every lifecycle event is recorded — program crashes, exits, recoveries, health restarts, cron runs (`cron_started`/`cron_exit`/`cron_spawn_failed`), queue drops, and daemon startup/shutdown. The store supports time/type/exit-code/text filtering and retention statistics via `super events` and the events API. The database is tuned for high write/query throughput: batched transactional inserts from a background writer, indexes aligned with the millisecond sort key, and WAL PRAGMA settings (large page cache, memory temp tables, capped WAL growth) are applied automatically. See [Event History](/docs/03-orchestration/events/history) for usage.

### `[child_logging]` — child process log capture

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `driver` | `file` \| `stdout` | `file` | Where captured child `stdout`/`stderr` lines go. `stdout` prints them (prefixed with `[name:source]`) to the daemon's own stdout; `file` writes to `{log_dir}/{id}.out` / `.err`. |
| `max_size_mb` | int | `10` | Max size per log file before rotation (MB). |
| `max_backups` | int | `5` | Number of rotated backups to keep; older backups are deleted (not an infinite archive). |
| `max_line_size_kb` | int | `16` | Max single-line length in KB; longer lines are truncated before disk/WebSocket. |
| `timestamp` | `local` \| `utc` \| `none` | `local` | Prefix each captured line with a timestamp. `local` → `[YYYY-MM-DD HH:MM:SS]`, `utc` → `[YYYY-MM-DDTHH:MM:SSZ]`, `none` → raw line. Applied when the daemon consumes the line; the WebSocket stream always carries the raw line. |

```toml
# super.toml — [child_logging]
[child_logging]
driver = "file"
max_size_mb = 10
max_backups = 5
max_line_size_kb = 16
timestamp = "local"
```

## `[audit]` — operation audit stream

Controls `logs/audit.jsonl` (authoritative structured audit stream), rotation/retention, chain HMAC, and audit-driven security alerts. See [Operation Audit](/docs/05-advanced-management/operation-audit).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `dir` | path | `[storage].log_dir` | Audit directory (absolute, or relative to `SUPER_ROOT`). |
| `retention_days` | int | `180` | Delete rotated `audit.jsonl.*` / `audit.log.*` segments older than this many days; `0` keeps them forever. |
| `max_file_mb` | int | `50` | Rotate the active file once it reaches this size (MB). |
| `hmac_key` | string | — | Optional HMAC-SHA256 key added to every record as `hmac`. |
| `hmac_key_file` | path | — | File containing the HMAC key (takes precedence over `hmac_key`). |
| `alert_failed_logins` | int | `10` | Per-IP failed/throttled authentications within the window before a `failed_login_threshold` alert; `0` disables. |
| `alert_failed_logins_window_secs` | int | `300` | Window for the failed-login threshold. |
| `alert_denied` | int | `20` | Per-IP denied requests within the window before a `denied_spike` alert; `0` disables. |
| `alert_denied_window_secs` | int | `300` | Window for the denied-request threshold. |

## Runtime settings (Web-managed)

A whitelist of non-secret, runtime-safe fields can be managed from **Settings → General** in the Dashboard (Admin only) or `GET`/`PUT /api/v1/settings`. Precedence is **Web override (`data/settings.json`) > `conf/super.toml` > built-in default**. Every setting has a default; `PUT` validates before persisting, applies immediately where noted, and writes a `settings.updated` audit record. Sending `null` for a key removes the override (reverts to `super.toml`/default). The overrides file is written atomically and owner-only (`0600`), and `super reload` keeps Web overrides on top of any `super.toml` edits.

| Key | Type | Default | Apply | Description |
| :--- | :--- | :--- | :--- | :--- |
| `logging.log_level` | string | `info` | immediate | Daemon tracing filter (validated as an `EnvFilter`). |
| `audit.retention_days` | int | `180` | immediate | Rotated audit segments kept (days; `0` = forever). |
| `audit.max_file_mb` | int | `50` | immediate | Rotate audit files at this size. |
| `audit.alert_failed_logins` | int | `10` | immediate | Failed-login alert threshold (`0` disables). |
| `audit.alert_failed_logins_window_secs` | int | `300` | immediate | Window for the failed-login threshold. |
| `audit.alert_denied` | int | `20` | immediate | Denied-request alert threshold (`0` disables). |
| `audit.alert_denied_window_secs` | int | `300` | immediate | Window for the denied-request threshold. |
| `server.auth_max_failures` | int | `20` | immediate | Per-IP failed-auth lockout threshold (`0` disables). |
| `server.auth_failure_window` | int | `60` | immediate | Failure/lockout window (seconds). |
| `server.flapping_window` | int | `60` | immediate | Flapping detection window (seconds). |
| `server.flapping_threshold` | int | `5` | immediate | Restarts allowed within the flapping window. |
| `storage.events_keep_days` | int | `30` | next maintenance pass | Event-history retention (days; `0` = keep all); applied on the next daily prune. |
| `child_logging.driver` | `file` \| `stdout` | `file` | next process start | Child log destination. |
| `child_logging.max_size_mb` | int | `10` | next process start | Child log rotation size. |
| `child_logging.max_backups` | int | `5` | next process start | Rotated child logs kept. |
| `child_logging.max_line_size_kb` | int | `16` | next process start | Max captured line length. |
| `child_logging.timestamp` | `local` \| `utc` \| `none` | `local` | next process start | Timestamp prefix for captured child lines. |

File-managed settings stay in `conf/super.toml` (or the environment) and appear **read-only** in the API/UI with a short apply note (`Restart required`, `Reload required`, or `Hidden · restart required`); secrets are masked and never returned: `server.host`, `server.port`, `server.socket`, `server.socket_only`, `server.socket_mode`, `server.daemon`, `server.pidfile`, `server.shutdown_timeout`, `server.request_timeout_secs`, `server.enable_docs`, `server.auth_secret`, `storage.data_file`, `storage.log_dir`, `storage.events_file`, `audit.dir`, `audit.hmac_key`, `license.key`, `include.files`, and `event_hooks` (count only).

> [!NOTE]
> **Notify plugin settings are not part of core runtime settings.** The licensed `notify` plugin owns `conf/notify.toml` and its own API (`/api/v1/system/notify*`) and Dashboard pages (**Settings → Notifications**); core settings responses never include notify fields.

## `[include]` — program stack files

Programs are declared in **stack files**, not in `super.toml`. `[include].files` lists glob patterns for those files; `superd` parses every match as a stack and applies it on daemon start and on `super reload`.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `files` | list of string | `[]` | Glob patterns for program stack files, e.g. `["conf/conf.d/*.toml"]`. **TOML is the default format** (`.toml` or no extension); legacy `.json` stacks are still parsed and can be mixed in the same glob. Relative patterns resolve under `SUPER_ROOT`; patterns containing `..` or resolving outside `SUPER_ROOT` are skipped, and each matched file is canonicalized so symlinks pointing outside the root are ignored. |

```toml
# super.toml — [include]
[include]
files = ["conf/conf.d/*"]
```

Stack file schema and per-program keys: the *Program stacks* section below.

## Program stacks — `conf/conf.d/*`

Programs are **not** declared in `super.toml` — `[[programs]]` / `[[program]]` tables there are ignored (`super check` reports them as an error). Programs load from **stack files** matched by `[include].files` (applied on daemon start and `super reload`), the API (`POST /api/v1/programs`), or the CLI (`super add`); all persist to `data/snapshot.json`.

A stack file is a TOML (default) or JSON document with `services = [...]` and an optional `prune` flag (**default `false`** when omitted — pruning never runs unless set to `true`). TOML uses one `[[services]]` table per program; JSON uses the legacy `{"services":[...]}` shape. See [Declarative Stacks](/docs/04-production-scenarios/delivery/declarative-stack) for a full example.

> [!NOTE]
> In TOML stacks, tagged values like `health_check` are written as an inline table — `health_check = { type = "tcp", port = 8080 }` — or a nested table (`[services.health_check]`); `[[array.of.tables]]` is rejected.

The keys below describe a **single program entry** — one item in a stack file's `services[]` array, or a create/update API payload. Multiple `services[]` entries are allowed per stack.

> [!NOTE]
> Keys such as `autostart`, `autorestart`, `exitcodes`, `startsecs`, and `stopsecs` align with [Supervisor](/docs/04-production-scenarios/migrations/vs-supervisor) for migration. Newer keys (`retry_limit`, `health_check`, `depends_on`, `artifact`, …) use snake_case. In stack JSON / API payloads, `stopwaitsecs` is accepted as an alias for `stopsecs`. OTA settings live under per-program `artifact` (including `download_timeout` / `verify_timeout`) — not under `[server]` or a global `[ota]` section.

### Identity & execution

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `name` | string | — | **Required.** Unique program name. |
| `command` | string | — | **Required.** Path to the executable. |
| `args` | list | `[]` | Command-line arguments. |
| `env` | dict | `{}` | Inline environment variables (`KEY = "VAL"`). |
| `env_file` | string | — | Path to a `.env` file loaded at spawn time. |
| `cwd` | string | — | Working directory. When unset, the program inherits superd's own working directory (the directory the daemon was started in — under systemd/launchd this is typically `/`). The effective value is shown in `super info` and the Dashboard. |
| `user` | string | — | Run as this user (requires root). |
| `group` | string | — | Logical group for batch control (e.g. `@backend`). |
| `numprocs` | int | `1` | Spawn N OS processes from this program (`super add --numprocs`). For workers / queue consumers — not a rolling dual-version deploy, and not Node cluster mode. See [Process Operations](/docs/02-essentials/process-control/#multi-process-programs-numprocs). |
| `process_name` | string | `{name}-{num}` | Name template when `numprocs > 1` (e.g. `worker-{num}`). Each instance gets `SUPER_PROCESS_NUM` / `SUPER_PROCESS_TOTAL`. |

### Restart & stop behaviour

`autostart` and `autorestart` are **independent**:

* **`autostart`** — start the program when `superd` boots.
* **`autorestart`** — restart the program **after it exits** (crash recovery).

Example: `autostart = false` with `autorestart = "true"` gives a manually started service that still recovers from crashes.

`super stop` and `super start` persist their effect: stop **holds** the program (and its cron schedule) down across daemon restarts; start clears the hold and sets `autostart = true`. See [State Across Daemon Restarts](/docs/02-essentials/process-control#state-across-daemon-restarts).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `autostart` | bool | `true` | Start on daemon boot. Cron programs skip boot-time start regardless. |
| `autorestart` | string | `unexpected` | `unexpected` — restart unless exit code is in `exitcodes`; `true` — always restart; `false` — never restart on exit. |
| `exitcodes` | list | `[0]` | Exit codes treated as success when `autorestart = "unexpected"`. |
| `retry_limit` | int | `3` | Max consecutive crash restarts before status becomes `Fatal`. |
| `startsecs` | int | `10` | Seconds of stable uptime before an exit resets the retry counter. |
| `stopsecs` | int | `[server].shutdown_timeout` | Per-program seconds to wait after SIGTERM before SIGKILL. Omit to use `[server].shutdown_timeout` (default `10`). TOML alias: `stopwaitsecs`. |
| `priority` | int | `999` | Boot-time autostart order; lower values start first. |

### Logging

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `stdout_logfile` | string | `{log_dir}/{uuid}.out` | Custom stdout log path (must resolve under `storage.log_dir`). |
| `stderr_logfile` | string | `{log_dir}/{uuid}.err` | Custom stderr log path (must resolve under `storage.log_dir`). |

### Orchestration

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `depends_on` | list | `[]` | Program names that must be **Healthy** before this one starts. References are validated on stack apply, create, and update: unknown names are rejected with `depends_on: unknown service(s): …`, and configurations that would close a dependency cycle are rejected with the cycle members listed (include stacks applied during daemon start/reload only warn, for backward compatibility). |
| `cron` | string | — | Cron expression (e.g. `0 0 * * * *`). See [Scheduled Tasks](/docs/02-essentials/scheduled-tasks). |
| `on_overlap` | string | `skip` | Cron overlap policy: `skip` (drop tick while previous run is active), `queue` (run after the current instance exits), or `kill` (terminate the running instance, then run). |
| `catchup` | string | `skip` | Cron catch-up policy for slots missed while the daemon was down: `skip` (drop), `latest` (backfill the most recent slot once), or `all` (backfill every missed slot, capped at 10). |
| `jitter_sec` | int | `0` | Max random delay in **seconds** added to each cron trigger to spread load. `0` disables jitter. |
| `max_concurrent` | int | `1` | Max overlapping cron runs allowed at once (1–64; `0` means the default). See [Scheduled Tasks](/docs/02-essentials/scheduled-tasks). |
| `max_queued` | int | `100` | Cap on queued cron firings when `max_concurrent` is reached and `on_overlap` is `queue`/`kill` (0–10000; `0` means the default). Firings beyond the cap are dropped and recorded as `queue_full` events. |
| `kill_after_secs` | int | `0` | Per-run wall-clock cap for cron runs, measured from process start. When a run exceeds it, the supervisor stops it (`SIGTERM`, then `SIGKILL` after `stopsecs`) and records a `cron_overtime_kill` event; the schedule keeps firing. `0` disables the cap. See [Scheduled Tasks](/docs/02-essentials/scheduled-tasks). |

### `artifact`

Per-program OTA / binary update settings (stack entry, create/update API, dashboard, or CLI `super update --artifact-*`). Storing an `artifact` does not download by itself — OTA starts when an **update** changes `checksum`. See [OTA Updates — When OTA runs](/docs/03-orchestration/ota-updates#when-ota-runs). Full flow: [OTA Updates](/docs/03-orchestration/ota-updates).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `source` | string | — | **Required** when triggering OTA. Download URL. Remote hosts must use HTTPS (HTTP allowed on loopback for dev). |
| `checksum` | string | — | **Required** when triggering OTA. SHA256 hex of the downloaded bytes (the archive when `extract` is true). |
| `destination` | string | — | **Required** when triggering OTA. Absolute path of the final binary on disk. |
| `extract` | bool | `false` | Unpack `.tar.gz` / `.tgz` / `.tar` / `.zip` and stage one payload file to `destination`. |
| `restart_policy` | string | `immediate` | `immediate`, `manual`, or `signal` / `signal:<name>`. See [OTA Updates](/docs/03-orchestration/ota-updates#restart_policy). |
| `download_timeout` | int | `60` | Max seconds for this artifact's HTTP download (connect + body). Raise for large/slow links. `0` disables the overall transfer timeout (a 10s connect timeout still applies). CLI: `--artifact-download-timeout`. |
| `verify_timeout` | int | `60` | Post-swap verification window (seconds). The new version must become Healthy within this window; on timeout the daemon rolls back. `0` disables. Without a live `health_check`, commit waits for `startsecs` (min 1s); if this timeout is shorter than that dwell, Super extends it automatically. CLI: `--artifact-verify-timeout`. |

```toml
# conf/conf.d/api.toml — optional artifact block on a service
[[services]]
name = "api"
command = "/usr/local/bin/api"
# …
[services.artifact]
source = "https://example.com/builds/api"
checksum = "a1b2c3d4e5f6789abcdef0123456789abcdef0123456789abcdef0123456789"
destination = "/usr/local/bin/api"
extract = false
restart_policy = "immediate"
# download_timeout = 60
# verify_timeout = 60
```

### `hooks`

Per-program lifecycle shell hooks. Full behavior table: [Lifecycle Hooks](/docs/03-orchestration/lifecycle-hooks).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `pre_start` | string | — | Run before spawn (off-actor task; the start waits for it); non-zero exit or 30 s timeout aborts start. |
| `post_start` | string | — | Run after PID assigned (async, 30 s cap). |
| `pre_stop` | string | — | Run before stop signal (off-actor task; signals wait for it, 30 s cap). |
| `post_stop` | string | — | Run after process exits (async, 30 s cap). |

### `health_check`

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `type` | string | — | **Required.** `tcp`, `http`, or `exec`. |
| `host` | string | `127.0.0.1` | For `tcp` checks. |
| `port` | int | — | For `tcp` checks. |
| `url` | string | — | For `http` checks. |
| `method` | string | `GET` | For `http` checks: `GET`, `HEAD`, or `POST`. |
| `command` | string | — | For `exec` checks. |
| `interval_secs` | int | `5` | Seconds between probes. `0` = default. |
| `timeout_secs` | int | `3` (tcp) · `5` (http) · `7` (exec) | Max seconds a single probe may take. `0` = default. |
| `start_period_secs` | int | `1` | Grace window after start during which probe failures do not count toward `max_failures`. Probes run immediately; the first success ends the window early. `0` = default. |
| `max_failures` | int | `3` | Consecutive failures before auto-restart; `0` disables auto-restart. Bounded by `retry_limit` — see [Health Checks](/docs/03-orchestration/health-checks#auto-restart--retry-limit). |

### `resource_limits` 💎

Schema fields are always accepted and stored. **Enforcement** (Linux cgroups v2 CPU/memory) requires the `isolation` plugin — without it, Super warns that limits are stored only. See [Resource Isolation](/docs/05-advanced-management/resource-isolation).

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `cpu_quota` 💎 | float | — | CPU quota in **cores** (`1.0` = one core, `0.5` = half a core). |
| `memory_limit` 💎 | int | — | Hard memory limit in **MB** (`1 MB = 1024² bytes`); kernel OOM-kills when exceeded. Caps RAM (`memory.max`), not swap — see [Resource Isolation](/docs/05-advanced-management/resource-isolation). |
| `memory_warn_percent` 💎 | int | `80` | Pre-kill warning threshold as % of `memory_limit` (Tier 1). `0` disables. |
| `memory_warn_headroom` 💎 | int | `0` | Also warn when live memory is within this many MB of the limit. `0` disables. |
| `memory_high` 💎 | int | `0` | Kernel soft limit in MB (cgroup `memory.high`, Tier 2, opt-in). `0` disables. |

## `[[event_hooks]]` *(OSS)*

Global event listeners: **local scripts** (JSON on stdin) or **native webhooks** (`url`). Distinct from licensed `conf/notify.toml` webhooks (`notify` plugin). Full reference: [Event Hooks](/docs/03-orchestration/events/hooks).

> [!WARNING]
> `[webhook]` is not supported in `super.toml`. `superd` and `super check` reject configs that still contain a `[webhook]` table. For IM-specific templates, use `conf/notify.toml` with the `notify` plugin.

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `command` | string | — | Shell command (`sh -c`). Receives JSON on stdin. Ignored when `url` is set. |
| `url` | string | — | HTTP(S) webhook URL. When set, the event JSON is `POST`ed here instead of running `command`. |
| `headers` | map | — | Extra headers for webhook mode (e.g. `Authorization`). |
| `events` | list | `["*"]` | Event names (`process_fatal`, …) or `"*"`. |
| `programs` | list | `["*"]` | Program names to match, or `"*"`. |
| `async` | bool | `true` | Run hook in background task (webhooks are fire-and-forget). |
| `timeout_secs` | int | `30` | Kill hook script / abort webhook request after N seconds. |
| `id` | string | — | Optional label for logs. |

## `conf/notify.toml` 💎

**Licensed plugin only** (`notify`). Separate from `super.toml`. Hot-reloadable webhook / IM channels. Schema and presets: [Event Notifications](/docs/05-advanced-management/event-notifications).

## System events & reactions

Super emits [System Events](/docs/03-orchestration/events/types) (`process_fatal`, `process_started`, etc.). Where to configure reactions:

| Mechanism | Config file | Edition | Status |
| :--- | :--- | :--- | :--- |
| Lifecycle hooks | per-program `hooks` (stack JSON / API) | OSS | ✅ Active |
| Event hooks | `super.toml` → `[[event_hooks]]` | OSS | ✅ [Event Hooks](/docs/03-orchestration/events/hooks) |
| Webhook notifications | `conf/notify.toml` | 💎 Licensed (`notify`) | ✅ [Event Notifications](/docs/05-advanced-management/event-notifications) |
