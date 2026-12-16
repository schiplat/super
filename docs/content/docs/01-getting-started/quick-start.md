---
title: "Quick Start"
weight: 2
description: "Start the server and manage processes dynamically via the API."
---

In this guide, we will start the **Super** daemon with a minimal configuration and use its **REST API** to dynamically register and start a demo HTTP server.

> [!NOTE]
> Before adding programs: read the [Managed Program Requirements](/docs/02-essentials/process-management-contract) — managed apps must run in the foreground and must not daemonize or escape Super's process group.

## 1. Minimal Configuration

Create a file named `super.toml`. We only need to configure the server port.

```toml
# super.toml

[server]
host = "127.0.0.1"
port = 9002
# auth_secret = "…"   # optional on loopback; required for non-loopback binds
```

> [!CAUTION]
> Default loopback bind keeps the API open for local CLI/scripts. Non-loopback binds **require** an auth gate — a non-empty [`auth_secret`](/docs/02-essentials/authentication/#admin-secret) or [OIDC SSO](/docs/02-essentials/sso/) — or the daemon refuses to start. Named API tokens (`su_…`), viewer/operator/admin roles, SSO, and the operation audit stream (`logs/audit.jsonl`) are built into `superd` in every edition. Prefer a firewall or reverse proxy if you expose the API.

If you use the repo's [example config](https://github.com/schiplat/super/blob/master/examples/demo/conf/super.toml), it also binds to port **9002** — keep CLI/API URLs in sync with your `super.toml`.

> [!NOTE]
> **Docker:** the official [`schiplat/super`](https://hub.docker.com/r/schiplat/super) image already ships a default `super.toml` under `/app/super/conf/` — skip to step 2 and use the **Docker** tabs below for the demo program.

## 2. Start the Daemon (OSS)

Run the daemon in the foreground (default — required under systemd). Layout, config init, and `--daemon`: [Installation — Instance layout](/docs/01-getting-started/installation/#instance-layout-and-config) and [Start by hand](/docs/01-getting-started/installation/#manual-start-by-hand).

```bash
superd
```

Without systemd, you may detach with `superd --daemon` (writes `$SUPER_ROOT/run/superd.pid` by default). Control programs and stop the daemon the same way either way (`super …`, `super shutdown`).

Expected output includes `Super Core starting...` and the listen address.

{{< tabs >}}
  {{< tab name="Docker" >}}
  The OSS image is **distroless** — it runs `superd` + `super` only (no shell, no Python). Map the API port and the demo HTTP port. Give the container a name so you can run CLI commands later:

  ```bash
  docker pull schiplat/super:latest

  docker run --rm --name super \
    -p 127.0.0.1:9002:9002 -p 127.0.0.1:8080:8080 \
    schiplat/super:latest
  ```

  The image binds `0.0.0.0` and ships a placeholder `auth_secret` in the baked `super.toml`. A placeholder is public knowledge and never authenticates anything: at startup superd generates a random **ephemeral admin secret** (persisted in `data/auth_secret.generated`, printed once to the container log). Core auth is **on** — every business API call needs that Bearer (Dashboard login, `super --token` / `super login`, or `Authorization: Bearer …`). `/health` stays open. Details: [Authentication](/docs/02-essentials/authentication/#admin-secret).

  ```bash
  # Host shell for steps 3–4: read the generated secret from the container log
  export SUPER_TOKEN=$(docker logs super 2>&1 | grep -oE '\b[a-f0-9]{48}\b' | tail -1)
  echo "SUPER_TOKEN=$SUPER_TOKEN"
  ```

  **`superd` runs inside the container; the CLI does not have to.** With `-p 127.0.0.1:9002:9002`, the HTTP API is on your host — use any option below for steps 3–4:

  | Option | When to use |
  | :--- | :--- |
  | **`curl`** | Zero install; copy/paste the REST examples |
  | **`super --server http://127.0.0.1:9002`** on the **host** | Day-to-day CLI (install the `super` binary from [GitHub Releases](/docs/01-getting-started/installation/#method-3-github-releases-or-build-from-source), or `docker cp` it out of the image — see [Installation — Docker CLI](/docs/01-getting-started/installation/#cli-on-the-host-containerized-superd)) |
  | **`docker exec super super …`** | Quick try without installing anything on the host |

  See [Installation — Docker](/docs/01-getting-started/installation/#method-1-docker-recommended) for custom mounts and subscription plugins.
  {{< /tab >}}
{{< /tabs >}}

Confirm the daemon is up before continuing:

```bash
curl http://127.0.0.1:9002/health
# {"status":"healthy","components":{"manager":"up","persistence":"up","web":"up"}}
```

> [!NOTE]
> The `/health` endpoint is an **unauthenticated liveness probe** — it only says the API is reachable. On default **loopback**, the REST API is open on the same port. With auth on (`auth_secret` set or SSO enabled), business endpoints require a Bearer while `/health` stays open.

## 3. Create Program via API

Open a new terminal. Pick the example that matches how you run `superd`:

> [!IMPORTANT]
> The **`schiplat/super` image does not include Python 3**. If you start Super with Docker, use the **Docker** tabs — not the Python example.

{{< tabs >}}
  {{< tab name="CLI" >}}
  Requires **Python 3** (`install.sh`, tarball, macOS, or Linux):

  ```bash
  super add --name demo-web \
    --autostart python3 -m http.server 8080
  ```
  {{< /tab >}}
  {{< tab name="REST API" >}}
  Requires **Python 3**:

  ```bash
  curl -X POST http://127.0.0.1:9002/api/v1/programs \
    -H "Content-Type: application/json" \
    -d '{
        "name": "demo-web",
        "command": "python3",
        "args": ["-m", "http.server", "8080"],
        "autostart": true,
        "health_check": {
            "type": "tcp",
            "port": 8080
        }
    }'
  ```
  {{< /tab >}}
  {{< tab name="Docker (CLI)" >}}
  Uses the static **`busybox`** binary baked into `schiplat/super`.

  **Host CLI** (recommended — install `super` once, talk to the mapped port). Bearer = the effective `auth_secret` (`$SUPER_TOKEN` from step 2):

  ```bash
  super --server http://127.0.0.1:9002 --token "$SUPER_TOKEN" add --name demo-web \
    --autostart /usr/local/bin/busybox httpd -f -p 8080
  ```

  **Or via `docker exec`** (no host install; container must be named, e.g. `--name super` in step 2). Read the secret inside the container, then pass it to the CLI:

  ```bash
  TOKEN=$(docker exec super /usr/local/bin/busybox cat /app/super/data/auth_secret.generated)
  docker exec -e SUPER_TOKEN="$TOKEN" super \
    /usr/local/bin/super add --name demo-web \
    --autostart /usr/local/bin/busybox httpd -f -p 8080
  ```
  {{< /tab >}}
  {{< tab name="Docker (REST API)" >}}
  Uses the static **`busybox`** binary baked into `schiplat/super`. Include the Bearer (`$SUPER_TOKEN` from step 2):

  ```bash
  curl -X POST http://127.0.0.1:9002/api/v1/programs \
    -H "Authorization: Bearer $SUPER_TOKEN" \
    -H "Content-Type: application/json" \
    -d '{
        "name": "demo-web",
        "command": "/usr/local/bin/busybox",
        "args": ["httpd", "-f", "-p", "8080"],
        "autostart": true,
        "health_check": {
            "type": "tcp",
            "port": 8080
        }
    }'
  ```
  {{< /tab >}}
{{< /tabs >}}

On success, the API returns a JSON array with the new program ID.

## 4. Verify Status

```bash
super list
# demo-web should show Running or Healthy
```

> [!NOTE]
> **Docker:** if `superd` runs in a container, auth is on — use `super --server http://127.0.0.1:9002 --token "$SUPER_TOKEN" list` or `docker exec -e SUPER_TOKEN="$TOKEN" super /usr/local/bin/super list` (`TOKEN=$(docker exec super /usr/local/bin/busybox cat /app/super/data/auth_secret.generated)`).

```bash
curl http://127.0.0.1:8080
# Python http.server: directory listing HTML
# Docker busybox httpd: often 404 on / — the port is up
```

## 5. Dashboard

Open **[http://127.0.0.1:9002](http://127.0.0.1:9002)**.

The embedded Dashboard loads (process list, logs, stack editor, Hot Reload). Optional [auth](/docs/02-essentials/authentication/#admin-secret) may prompt for login.

**With the `notify` plugin:** the shell additionally shows the **Notifications** settings pages (`/settings/notify/*`) — see [Dashboard](/docs/02-essentials/web-ui).

---

## Next Steps

*   [Installation](/docs/01-getting-started/installation/) — binaries, `install.sh`, instance layout, OS services
*   [Getting Started](/docs/01-getting-started/) — section overview
*   [A Django application under Super](/docs/02-tutorials/django-postgres-celery/) — Gunicorn and Celery against external Postgres and Redis
*   [API Reference](/docs/06-internals/api-reference) — stop, restart, historical logs
*   [Configuration](/docs/02-essentials/configuration) — persistent `super.toml`
*   [Dependency Orchestration](/docs/03-orchestration/dependencies)

---

## Appendix: Licensed Plugins 💎

Licensed Super Pro capabilities (resource isolation, event notifications) ship as **signed plugin libraries** — `.so` on Linux, `.dylib` on macOS. They run on the **same `superd` and `super` binaries**; there is no separate "Pro daemon". Authentication, RBAC, SSO, and the operation audit log are already built into `superd` — a license does not change them. Enabling licensed mode adds two things from your subscription delivery:

| Piece | Where | Notes |
| :--- | :--- | :--- |
| **`[license].key`** | `conf/super.toml` | Signed license authorizing your plugins |
| **Plugin libraries** (`notify`, `isolation`) | `$SUPER_ROOT/plugins/` | `notify` — webhook notifications; `isolation` — cgroup limits (Linux) |

```text
$SUPER_ROOT/
├── conf/
│   └── super.toml        # [license].key
└── plugins/              # authorized .so / .dylib (filenames match the signed claims)
```

> `$SUPER_ROOT` is resolved from the [`SUPER_ROOT` environment variable](/docs/06-internals/environment-variables#super_root) (then the binary layout, then the working directory).

**Install and restart:**

```bash
# 1. Copy the plugin libraries from your subscription delivery package
cp /path/to/subscription/plugins/* "$SUPER_ROOT/plugins/"

# 2. Add [license].key to conf/super.toml

# 3. Restart superd — it verifies the license, then loads the authorized plugins
```

> [!IMPORTANT]
> Plugins load only when listed in the signed license claims and present under `$SUPER_ROOT/plugins/`; a missing granted plugin logs a warning and `super check` reports it, while older licenses that also list retired ids (`security`, `ui`) keep working (those grants are no-ops). Without a valid `[license].key`, `superd` runs in OSS mode and ignores `plugins/`. See [Licensed deployments](/docs/02-essentials/authentication#licensed-deployments).

**Day-to-day access** works the same in both modes: sign in with `auth_secret` or SSO, create a named Admin token, then prefer `su_…` tokens:

```bash
super login <auth_secret>
super token create admin --role admin
super token list
```

**Next.** Day-to-day topics (config, auth, Dashboard) are under **[Essentials](/docs/02-essentials/)**. RBAC, the operation audit log, isolation, and notify are under **[Advanced Management](/docs/05-advanced-management/)**. You can request a **free 90-day Super Pro trial** ([Portal claim](https://platform.ddl.sconts.com/portal/claim?product=super-pro&plan=first-trials-001)); compare editions in the [feature matrix](/docs/07-editions/feature-matrix/).
