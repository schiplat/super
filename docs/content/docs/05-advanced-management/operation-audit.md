---
title: "Operation Audit"
weight: 4
description: "Track 'Who did What and When'."
---

Operation auditing is **built into `superd` in every edition**: the core writes `logs/audit.log` directly — no plugin or license is required. Authentication events (SSO sign-ins, denied identities, sessions) stay in `data/auth.db` and are shown on Settings → SSO; the operation audit log below is a separate file.

### Audit Logging

For compliance and security analysis, knowing the current state isn't enough—you need a history of changes. Super appends every **authenticated API mutation** (any non-GET request) to a write-only audit log, plus system lifecycle lines for a complete timeline. Reads are not operations and are skipped.

Writes are **best-effort** on a bounded background queue — a slow disk never becomes an availability lever for the API. If the queue fills, the line is dropped with a stderr notice.

## Log Format

Audit logs are stored separately from application logs, in `$SUPER_ROOT/logs/audit.log` (or the configured log directory). They follow a structured text format:

```text
[TIMESTAMP] IP=... User=[NAME (ROLE)] Action=METHOD Path=URI Status=CODE
```

## Example Entries

**1. Admin logs in and creates a token:**
```text
[2023-10-27 10:00:01] IP=192.168.1.50 User=[RootAdmin (Admin)] Action=POST Path=/api/v1/auth/tokens Status=201
```

**2. Operator restarts a service:**
```text
[2023-10-27 10:05:23] IP=192.168.1.50 User=[ci-bot (Operator)] Action=POST Path=/api/v1/programs/api-server/restart Status=200
```

**3. Viewer attempts unauthorized action (Denied):**
```text
[2023-10-27 10:15:00] IP=10.0.0.5 User=[guest (Viewer)] Action=DELETE Path=/api/v1/programs/db Status=403
```

## System Events

Internal system lifecycle events are also recorded in the audit log for a complete timeline:

```text
[2023-10-27 09:00:00] [SYSTEM] Superd Boot: production-server-01
[2023-10-27 09:00:01] [SYSTEM] Process 'api-server' started.
[2023-10-27 14:30:00] [SYSTEM] 🚨 FATAL: 'worker-proc' - Stopped after 3 retries.
```
