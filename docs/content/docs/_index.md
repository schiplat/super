---
title: "Documentation Center"
weight: 1
description: "Comprehensive guides, architectural deep dives, and API references for Project Super."
---

Welcome to the **Project Super** documentation. Whether you are setting up your first process, orchestrating a complex edge topology, or migrating from legacy tools, this guide covers everything you need.

[← Project Super homepage](/)

---

## OSS vs Licensed — how to read this documentation

Project Super ships as **one open-source binary** (`superd` + `super`) — there are no separate installers or editions. Two **run modes** differ only by whether licensed plugins are loaded:

| | **OSS** | **Licensed** |
| :--- | :--- | :--- |
| Binary | `superd` + `super` (MIT, free) | Same binaries — nothing to reinstall |
| Plugins | none | `[license].key` + `plugins/*` from your subscription (Super Pro) |
| Adds | Core process management (incl. `numprocs` workers), OTA, health checks, cron, event hooks, **embedded Dashboard**, auth (`auth_secret`, named API tokens, **OIDC SSO** with Signet recommended, RBAC), operation audit (`logs/audit.jsonl`) | cgroups limits (`isolation`, Linux), notifications (`notify`) and its dashboard page |
| How to enable | install & run | add a license key and plugin libraries |

Pages mark licensed capabilities with **💎** / "Licensed"; "Super Pro" is the brand name of the commercial plugin set ([Get Super Pro](/go/pro/)). The authoritative edition model, terminology, and switching guide live in [Editions](/docs/07-editions/).

---

## Start Here

If you are new to Project Super, start with the basics to get your daemon up and running — then follow a worked example.

{{< cards >}}
  {{< card link="/docs/01-getting-started" title="Getting Started" subtitle="Installation, Quick Start, and first-time setup." >}}
  {{< card link="/docs/02-tutorials" title="Tutorials" subtitle="A Django application under Super — web and workers on external DB/broker." >}}
  {{< card link="/docs/02-essentials" title="Core Essentials" subtitle="Configuration, authentication, Dashboard, logging, and process operations." >}}
{{< /cards >}}

---

## Core Features & Orchestration

Unlock the full potential of Super with advanced orchestration and dependency management.

{{< cards >}}
  {{< card link="/docs/03-orchestration" title="Orchestration" subtitle="Manage dependencies, health checks, and Atomic OTA updates." >}}
  {{< card link="/docs/05-advanced-management" title="Advanced Management" subtitle="Licensed plugins: RBAC, audit, cgroup isolation, and production alerting." >}}
{{< /cards >}}

---

## Production & Architecture

Best practices for running Super in mission-critical environments.

{{< cards >}}
  {{< card link="/docs/04-production-scenarios" title="Production Scenarios" subtitle="Migration guides (PM2/Supervisor), Stability patterns, and Observability." >}}
  {{< card link="/docs/06-internals" title="Internals & Reference" subtitle="CLI / Config / API References and Design Philosophy." >}}
{{< /cards >}}

---

## Developer Guide

Build Super from source, understand the codebase, or hook custom logic into the process lifecycle.

{{< cards >}}
  {{< card link="/docs/09-development" title="Developer Guide" subtitle="Repository layout and the in-process Extension trait." >}}
  {{< card link="/docs/09-development/building-from-source" title="Building from Source" subtitle="Toolchain, workspace crates, test commands, and a local dev instance." >}}
  {{< card link="/docs/09-development/writing-extensions" title="Writing Extensions" subtitle="Hook custom Rust logic into the super-core lifecycle." >}}
{{< /cards >}}

---

## Roadmap & releases

{{< cards >}}
  {{< card link="https://github.com/schiplat/super/blob/master/ROADMAP.md" title="Roadmap" subtitle="Near-term backlog and longer-term product directions (ROADMAP.md)." >}}
  {{< card link="/docs/08-changelog" title="Changelog" subtitle="What shipped in each release." >}}
{{< /cards >}}

