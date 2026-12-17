---
title: "Configuration"
weight: 2
description: "Understanding the super.toml configuration file format."
---

Super uses TOML (Tom's Obvious, Minimal Language) for configuration. The daemon reads `$SUPER_ROOT/conf/super.toml`; `SUPER_ROOT` defaults to the directory containing the `bin/` next to the `superd` executable, or the current working directory (see [Config Reference — Instance layout](/docs/06-internals/config-reference#instance-layout-super_root) and [Environment Variables](/docs/06-internals/environment-variables#super_root)). The CLI's offline tools (`super check`) additionally probe `super.toml`, `conf/super.toml`, and `/etc/super/super.toml`.

## Server Configuration

The `[server]` section controls the `superd` daemon itself. Example from `conf/super.toml`:

```toml
# conf/super.toml

[server]
# The IP and port for the API and Dashboard
host = "127.0.0.1"
port = 9002

# Optional: enable admin Bearer auth (required for non-loopback binds unless SSO is enabled)
# auth_secret = "your-own-long-random-string"

# Failed-auth throttling: 20 failures within 60s lock that IP out for the
# window. Applies to Bearer/token auth. 0 disables.
# auth_max_failures = 20
# auth_failure_window = 60

# Graceful shutdown timeout (seconds)
shutdown_timeout = 10

# Flapping detection (e.g., max 5 restarts in 60 seconds)
flapping_window = 60
flapping_threshold = 5

# Self-daemonize (Unix only). Keep false under systemd/Docker.
# CLI overrides: --daemon / --foreground. See Config reference.
# daemon = false
# pidfile = "run/superd.pid"   # default when daemonizing; relative to SUPER_ROOT

[logging]
# Daemon's own log level (debug, info, warn, error)
log_level = "info"
```

> [!CAUTION]
> OSS defaults to `host = "127.0.0.1"`. Binding beyond loopback **requires** a non-empty [`auth_secret`](/docs/02-essentials/authentication/) (or the daemon refuses to start). On loopback, set `auth_secret` if you want the same gate. Prefer a firewall or reverse proxy when exposing the port.

> [!NOTE]
> Default is **foreground** (correct for systemd `Type=simple` and containers). Optional `[server] daemon = true` / `superd --daemon` detaches without systemd; do not combine with a systemd unit. Full keys: [Config reference — `[server]`](/docs/06-internals/config-reference/#server).

### OSS security defaults (fail-closed)

Super defaults to **restrictive, fail-closed** behaviour in OSS. You can opt into broader exposure, but the daemon will not silently widen the attack surface:

| Area | Default behaviour | How to change (if you accept the risk) |
| :--- | :--- | :--- |
| **API bind / auth** | Loopback open; non-loopback requires an auth gate (`auth_secret` or [OIDC SSO](/docs/02-essentials/sso/)) | Set `auth_secret` or enable SSO — see [Authentication](/docs/02-essentials/authentication/) |
| **Custom log paths** | `stdout_logfile` / `stderr_logfile` must resolve under `storage.log_dir` | Use paths inside `log_dir` (relative paths are joined there) |
| **OTA downloads** | Remote URLs must be **HTTPS**; cloud metadata endpoints blocked | Use HTTPS release URLs; loopback HTTP allowed for local dev only |
| **Health HTTP probes** | `http://` and `https://` only; no file or exotic schemes | Point probes at your service URLs |
| **Plugin libraries** | Loaded only from `$SUPER_ROOT/plugins/` after license verification | Ship authorized `.so` / `.dylib` from your subscription package |
| **Include stacks** | `[include].files` globs outside `SUPER_ROOT` are skipped | Keep stack files (TOML or JSON) under your install root |
| **API responses** | Env keys matching `SECRET`, `PASSWORD`, `TOKEN`, `KEY`, `CREDENTIAL` are masked | See [Environment & Secrets](/docs/02-essentials/environment-secrets) |
| **Swagger UI** | Off by default (`enable_docs = false`); when on, served at `/api/docs` | Set `enable_docs = true` only on trusted localhost setups |

See [Authentication](/docs/02-essentials/authentication/) and [SECURITY.md](https://github.com/schiplat/super/blob/master/SECURITY.md) for the full OSS security model.

## Data Storage & Event Retention

The `[storage]` section controls where Super keeps its data files. Example from `conf/super.toml`:

```toml
# conf/super.toml — [storage]
[storage]
data_file = "./data/snapshot.json"  # runtime program snapshot
events_file = "./data/events.db"    # SQLite event history (default)
events_keep_days = 30               # prune events older than 30 days; 0 = keep everything
```

- **Event history** is written to `events_file` (SQLite, WAL mode). Default retention is **30 days** (`events_keep_days`); set `0` to keep everything. Pruning runs once per day.
- `data_file` is the program snapshot persisted at runtime — see [Snapshot persistence & restore](/docs/04-production-scenarios/delivery/snapshot-and-restore).
- Relative paths resolve under `SUPER_ROOT`. Full key reference: [Config reference — `[storage]`](/docs/06-internals/config-reference/#storage).

## Runtime Settings (Web-managed)

A whitelist of runtime-safe fields (`logging.log_level`, `[audit]` retention/size/alert thresholds, `[server]` auth throttle and flapping thresholds, `[storage].events_keep_days`, and `[child_logging]`) can be changed from **Settings → General** in the Dashboard (Admin only) or via `GET`/`PUT /api/v1/settings` without editing `conf/super.toml`. Precedence is **Web override (`data/settings.json`) > `conf/super.toml` > built-in default**; every setting has a default and is validated on save. Changes apply immediately where possible (next maintenance pass for event retention, next process start for child logging) and are recorded as `settings.updated` in the audit stream. Listener, auth-secret, storage-path, license, and HMAC-key settings stay file-managed and are shown read-only. See [Config Reference — Runtime settings](/docs/06-internals/config-reference/#runtime-settings-web-managed).

> [!NOTE]
> Notify plugin settings are managed separately under **Settings → Notifications** (`conf/notify.toml`); they are not part of core runtime settings.

## Program Configuration

Programs are **not** declared in `super.toml`. Define them via stack files, the API, or the CLI — Super persists them to `data/snapshot.json` and reloads them on start.

> [!WARNING]
> `[[programs]]` / `[[program]]` tables in `super.toml` are **ignored**. `super check` flags them as an error. Programs load only from `[include]` stacks (`conf/conf.d/*`), the API, and `data/snapshot.json`.

| Source | How | Persisted to |
| :--- | :--- | :--- |
| Stack files | `conf/conf.d/*` (TOML default, JSON compatible), matched by `[include].files` | `data/snapshot.json` |
| CLI | `super add --name my-worker --autostart /usr/local/bin/worker` | `data/snapshot.json` |
| HTTP API | `POST /api/v1/programs` | `data/snapshot.json` |

### Stack files (declarative, TOML default)

Point `super.toml` at your stack directory once with `[include].files` (a glob list of stack files):

```toml
# super.toml
[include]
files = ["conf/conf.d/*"]
```

Stack files are **TOML by default** (`.toml` or no extension); legacy `.json` stacks keep working. Then create files under `conf/conf.d/` — each file is a **stack** applied on daemon start and on `super reload`:

```toml
# conf/conf.d/my-worker.toml
prune = false

[[services]]
name = "my-worker"
command = "/usr/local/bin/worker"
args = ["--config", "/etc/worker.conf"]
cwd = "/tmp"
autostart = true
```

`prune = false` (the default when omitted) never removes programs. **`prune = true` removes every managed program that is not listed in the stack** — keep it false unless the file is the complete desired inventory. See [Declarative stacks](/docs/04-production-scenarios/delivery/declarative-stack).

### Environment Variables

You can inject environment variables into the process. Example file `conf/conf.d/my-worker.json`:

```json
{
  "services": [
    {
      "name": "my-worker",
      "command": "./app",
      "env": {
        "NODE_ENV": "production",
        "DB_HOST": "10.0.0.5"
      }
    }
  ]
}
```

> [!NOTE]
> Super automatically injects metadata variables like `SUPER_ID`, `SUPER_NAME`, and `SUPER_HOSTNAME` into the child process.

### User & Group

If running as root, you can drop privileges to a specific user. Example: `services[]` entry in a stack file (`conf/conf.d/*.json` or `*.toml`):

```json
{
  "services": [
    {
      "name": "safe-service",
      "command": "./app",
      "user": "www-data"
    }
  ]
}
```

### Advanced Settings (OSS)

Dependency orchestration — the `depends_on` array names programs that must be **Healthy** first. Example: `services[]` entry in a stack file:

```json
{
  "services": [
    { "name": "database", "command": "./db", "health_check": { "type": "tcp", "port": 5432 } },
    { "name": "heavy-job", "command": "./processor", "depends_on": ["database", "redis"] }
  ]
}
```

Unknown names are rejected when the config is submitted (`depends_on: unknown service(s): …`), and so are configurations that would close a dependency cycle (`depends_on: dependency cycle detected involving: …`). A dependency that exists but is not yet healthy keeps the dependent in `WAITING` until it turns Healthy — see [Health Checks](/docs/03-orchestration/health-checks).

### Plugin-only blocks 💎

The following require **licensed plugins** (resource limits on Linux). OSS accepts `resource_limits` in the API schema but does not enforce them without the matching plugin. Example: `services[]` entry in a stack file:

```json
{
  "services": [
    {
      "name": "heavy-job",
      "command": "./processor",
      "resource_limits": {
        "memory_limit": 512,
        "cpu_quota": 0.5
      }
    }
  ]
}
```

### Scheduled tasks

Cron scheduling is built into OSS `superd`. See [Scheduled Tasks](/docs/02-essentials/scheduled-tasks). Example: `services[]` entry in a stack file:

```json
{
  "services": [
    {
      "name": "nightly-backup",
      "command": "/scripts/backup.sh",
      "cron": "0 0 2 * * *"
    }
  ]
}
```

See [Resource Isolation](/docs/05-advanced-management/resource-isolation) and [Scheduled Tasks](/docs/02-essentials/scheduled-tasks).

### OTA `artifact`

Per-program binary updates use an `artifact` block on the stack entry / API payload — **not** keys under `[server]` in `super.toml`. Optional timeouts default to **60** seconds:

| Field | Default | Role |
| :--- | :--- | :--- |
| `download_timeout` | `60` | HTTP download deadline (`0` = no overall transfer timeout) |
| `verify_timeout` | `60` | Post-swap health window before auto-rollback (`0` = disable) |

Full field list and examples: [Config reference — `artifact`](/docs/06-internals/config-reference#artifact) · [Atomic OTA Updates](/docs/03-orchestration/ota-updates).

### Restart & stop behaviour

Supervisor-compatible restart and stop settings. Example: `services[]` entry in a stack file:

```json
{
  "services": [
    {
      "name": "api-server",
      "command": "/usr/local/bin/api",
      "autostart": true,
      "autorestart": "unexpected",
      "exitcodes": [0],
      "retry_limit": 3,
      "startsecs": 10,
      "stopsecs": 30,
      "priority": 100
    }
  ]
}
```

For a full list of options, see the [Config Reference](/docs/06-internals/config-reference). Cron scheduling: [Scheduled Tasks](/docs/02-essentials/scheduled-tasks).
