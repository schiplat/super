---
title: "Advanced Management"
weight: 6
description: "Built-in RBAC and operation audit; paid Super Pro plugins are limited to isolation (cgroup limits) and notify (alerting)."
---

> [!NOTE]
> **Access Control (RBAC)** and **Operation Audit** are built into `superd` in every edition — they live here because they are day-to-day governance tools, not because they need a license. The only **paid plugins** are **`isolation`** (Linux cgroup limits) and **`notify`** (production alerting); both require a Super Pro subscription. Each page states what it requires.

> [!TIP] Free 90-day trial
> Super Pro is available with a **free 90-day trial license** ([Portal claim](https://platform.ddl.sconts.com/portal/claim?product=super-pro&plan=first-trials-001)). Compare editions in the [feature matrix](/docs/07-editions/feature-matrix/).

As your infrastructure grows — shared hosts, public binds, regulated environments — **governance** becomes critical: who may restart a process, whether a memory leak can take down the machine, and how incident bursts reach your IM channels without flooding them.

### In this section

*   [**Access Control (RBAC)**](./access-control): Viewer / Operator / Admin roles for API tokens and SSO sessions (built-in).
*   [**Operation Audit**](./operation-audit): `logs/audit.jsonl` — hash-chained audit stream with query/export/verify, alerts, and Settings → Audit (built-in).
*   [**Resource Isolation**](./resource-isolation): CPU and memory limits via cgroups (`isolation` — paid plugin, Linux).
*   [**Event Notifications**](./event-notifications): IM/webhook alerts with **storm suppression** — cooldown, batch summaries, and cross-event inhibition (`notify` — paid plugin).

Related Essentials (always available):

*   [**Authentication**](/docs/02-essentials/authentication/) — `auth_secret`, named API tokens (`su_…`), [Signet OIDC SSO](/docs/02-essentials/sso/) (the only officially supported IdP).
*   [**Dashboard**](/docs/02-essentials/web-ui/) — embedded shell; its **Notifications** page appears when the `notify` plugin is loaded.
