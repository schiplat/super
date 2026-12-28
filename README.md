# Project Super

**The API-First, Lightweight Process Orchestrator for the Edge.**

Super is a modern replacement for tools like [Supervisor](https://supervisord.org/) or [PM2](https://pm2.keymetrics.io/), built with **Rust**. It is designed for edge computing, cloud-edge collaboration, and high-performance servers.

> **Documentation:** [https://super.docs.sconts.com/docs/](https://super.docs.sconts.com/docs/)

## Core Features

* **Single binary** — Rust `superd` process manager; TOML or REST config; CLI, HTTP API, and an **embedded Dashboard**
* **Ordered orchestration** — `depends_on` + health gates for startup; group/batch start·stop·restart follow dependency order (reverse on stop); declarative stacks
* **Migration import** — `super import supervisor <conf>` turns an existing Supervisor INI into a Super stack (preview / dry-run / collision modes); see the [Supervisor migration guide](https://super.docs.sconts.com/docs/04-production-scenarios/migrations/vs-supervisor/#import-tool-super-import-supervisor)
* **Multi-process programs** — `numprocs` starts N workers from one definition (`process_name`, `SUPER_PROCESS_NUM` / `SUPER_PROCESS_TOTAL`); not Node cluster / zero-downtime reload
* **Lifecycle hooks** — `pre_start`, `post_start`, `post_stop`, and global event hooks
* **Observability** — WebSocket logs, historical logs API, system metrics
* **Auto-recovery** — Supervisor-compatible `autorestart`, `exitcodes`, `startsecs`

## Dashboard

The binary ships with an embedded web Dashboard — no separate install:

<p align="center">
  <img src="docs/static/images/_super_flow.gif" alt="Super Web UI — full feature preview" width="900" />
</p>
<p align="center"><sub>A full preview of the Super Web UI — the embedded Dashboard, end to end: overview, programs, live logs, events, metrics, settings, and more.</sub></p>

## Quick Start

<p align="center">
  <img src="examples/demo/tapes/out/quick-start.gif" alt="Deploy Super, create a program, and day-to-day CLI ops" width="900" />
</p>

<p align="center"><sub>OSS host CLI — deploy → create <code>demo-web</code> → list / info / logs / restart. Full walkthrough: <a href="https://super.docs.sconts.com/docs/01-getting-started/quick-start/">Quick Start docs</a>.</sub></p>

### Install script (Linux / macOS / FreeBSD)

```bash
curl -fsSL https://github.com/schiplat/super/releases/latest/download/install.sh | sh
```

Installs `superd` and `super`, creates a minimal instance root (`/opt/super` or `~/.super`), installs bash/zsh/fish completions, and enables an OS service (**systemd** on Linux, **launchd** on macOS, **rc.d** on FreeBSD) with boot start. Verifies the SHA-256 of the release archive.

Options: `--version`, `--prefix`, `--root`, `--user` / `--system`, `--no-service`, `--no-start`, `--no-init`, `--no-completions`, `--no-sudo`.

Bleeding-edge (may differ from the latest tagged binaries): `curl -fsSL https://raw.githubusercontent.com/schiplat/super/master/install.sh | sh`.

### Docker

Docker image (`linux/amd64`, `linux/arm64`). **This is the supported path on Windows** (Docker Desktop or WSL2) — there is no native `superd.exe` release. The image binds `0.0.0.0` with placeholder `auth_secret = "CHANGE-ME-BEFORE-EXPOSE"` (replace before publishing beyond the host); publish only to loopback on the host unless you intentionally expose the API:

```bash
docker pull schiplat/super:latest
docker run --rm -p 127.0.0.1:9002:9002 schiplat/super:latest
```

With a custom config directory:

```bash
docker run --rm -p 127.0.0.1:9002:9002 -v ./packaging/docker/conf:/app/super/conf schiplat/super:latest
```

### From source

Requires **Rust 1.85+** (stable):

```bash
git clone https://github.com/schiplat/super.git && cd super
make build
./target/release/superd              # foreground (default; use under systemd/Docker)
# ./target/release/superd --daemon   # optional Unix self-daemonize without systemd
```

### CLI

```bash
super add --name redis --autostart /usr/bin/redis-server
super list
super logs <id> --tail
# From Supervisor: preview then import
# super import supervisor /etc/supervisor/conf.d/app.conf --dry-run
super shutdown                       # stop superd (foreground or --daemon)

# Shell completions (bash, zsh, fish, elvish, powershell)
# super completions zsh > "${fpath[1]}/_super"
```

Diagnose a setup (config, daemon connectivity, license, daemon/pidfile hints) in one shot:

```bash
super doctor
```

See [Installation](https://super.docs.sconts.com/docs/01-getting-started/installation/) for `install.sh` (systemd / launchd / rc.d), manual units (`superd --foreground`), and optional `--daemon`.

## Benchmarks

Measured, not marketed: an open benchmark suite ([`tools/benchmark/`](tools/benchmark/)) runs superd against supervisord and pm2 on identical workloads — same payload binary, same process counts, same crash seeds. Highlights from the [published measurement page](https://super.docs.sconts.com/docs/04-production-scenarios/benchmarks/) (4 vCPU / 7.8 GiB lab host, medians):

| | superd | supervisord | pm2 |
|--|--------|-------------|-----|
| Daemon RSS, 50 → 500 idle processes | 21 → 37 MB | 25 → 33 MB | 66 → 116 MB |
| Status query p50 | **4.2 ms** | 113 ms | 106 ms |
| Hot reload | **3.9 ms** | 236 ms | 98 ms |
| Log drain per child (burst) | **814k lines/s** | 3.37M | 532k |
| Listening ports on day 0 | **0** | 1 | 0 |

superd's log consumer also streams and timestamps while it drains; the raw-drain comparison is disclosed rather than hidden. Licensed mode (two plugins) costs +12 MB of flat RSS.

## Production readiness

Super `1.x` is production-ready. Every release is held to the same public contract:

- **Stability** — no known panic paths in the daemon on malformed config or API input; graceful degradation when a plugin fails.
- **Upgrade safety** — OTA updates are transactional (backup → verify → commit/rollback) and covered by integration tests.
- **Security defaults** — fail-closed network binding, signed-plugin verification, and no secrets in API/CLI output; `cargo audit` clean on release branches.
- **Operability** — `super doctor` diagnoses a deployment end-to-end; logs and metrics are sufficient to triage without a debugger.
- **API stability** — the REST API and the plugin C ABI (`PLUGIN_API_VERSION`) are versioned; breaking changes ship only with a major bump and migration notes.

Notable changes land in the [changelog](https://super.docs.sconts.com/docs/08-changelog/).

## Documentation

| Topic | Link |
|-------|------|
| Getting started | [Docs](https://super.docs.sconts.com/docs/01-getting-started/) |
| Configuration | [Config reference](https://super.docs.sconts.com/docs/06-internals/config-reference/) |
| API | [API reference](https://super.docs.sconts.com/docs/06-internals/api-reference/) |
| Changelog | [Changelog](https://super.docs.sconts.com/docs/08-changelog/) |

### AI skills

Want your AI assistant (Cursor, Claude, Copilot, …) to configure and troubleshoot Super correctly? Point it at [`docs/SKILL.md`](docs/SKILL.md) (e.g. from `CLAUDE.md`, `.cursor/rules`, or pasted into the prompt). It covers everyday commands, the `super.toml` / stack JSON schema, cron & health semantics, and common failure modes — and helps avoid the usual supervisor/PM2 semantic mix-ups.

## Repository layout

| Path | Role |
|------|------|
| `common/` `core/` `cli/` `superd/` | Cargo workspace crates (`superd` + `super` CLI) |
| `packaging/docker/` | Official image Dockerfile + baked-in conf (was `dockerbuild/`) |
| `packaging/contrib/` | Default `super.toml` + systemd / launchd / rc.d templates (copied into release tarballs as `contrib/`) |
| `examples/demo/` | Sample `SUPER_ROOT`-style conf and stack files |
| `tools/benchmark/` | Peer benchmark suite |
| `tools/scripts/` | Install smoke + OTA e2e helpers |
| `docs/` | Public Hugo documentation site |
| `install.sh` | Release install script (kept at repo root for stable download URLs) |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Security issues: [SECURITY.md](SECURITY.md). Community standards: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

Licensed under the **[MIT License](LICENSE)**.