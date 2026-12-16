---
title: "Access Control (RBAC)"
weight: 2
description: "Viewer / Operator / Admin roles for API tokens and SSO sessions."
---

Role-based access control is **built into `superd` in every edition** — the same `viewer` / `operator` / `admin` roles apply to named API tokens (`su_…`) and [OIDC SSO](/docs/02-essentials/sso/) sessions. No plugin is needed.

When multiple engineers manage a system, you don't want everyone to have `root` access. Each credential carries a role, and every request is checked against it.

## Available Roles

| Role | Permissions | Ideal For |
| :--- | :--- | :--- |
| **Viewer** | **Read-Only**. Process status, logs, metrics; stack/notify configs with secrets redacted. Can list and renew own token. | Developers debugging issues, Dashboard displays. |
| **Operator** | **Operational Actions**. Create programs; manage notification channels; Start, Stop, Restart, and Signal processes. Cannot edit/delete programs, apply stack, or revoke tokens. Stack reads are redacted. Can list and renew own token. | SREs, On-call engineers, Automated Watchdogs. |
| **Admin** | **Full Access**. Program CRUD, plaintext configs, all tokens, audit stream query/export/verify, disable `auth_secret`, system reload/shutdown. | System Administrators, CI/CD Deployment pipelines. |

Roles for SSO sessions come from your ordered role rules and are re-evaluated on every request; token roles are fixed at creation (and preserved by renew).

The audit stream (`GET /api/v1/audit`, `/api/v1/audit/export`, `/api/v1/audit/verify`) is **Admin-only**; Viewer and Operator receive `403`, which is itself recorded as `auth.denied`. See [Operation Audit](/docs/05-advanced-management/operation-audit/).

## Usage Example

### Scenario: The Junior Developer

You want a developer to be able to view logs and restart their service, but not delete the database service or change the root configuration.

**1. Create an Operator Token** (Admin `su_…` token, or `auth_secret` during an active root bootstrap session):

```bash
curl -X POST http://127.0.0.1:9002/api/v1/auth/tokens \
  -H "Authorization: Bearer <admin-token-or-auth_secret>" \
  -H "Content-Type: application/json" \
  -d '{"name":"dev-team","role":"operator"}'
```

After the first Admin token exists, an Admin may optionally **disable** `auth_secret` — see [Authentication](/docs/02-essentials/authentication#optional-disable-auth_secret).

**2. Developer usage:**

```bash
# Restart allowed
curl -X POST -H "Authorization: Bearer su_..." \
  http://127.0.0.1:9002/api/v1/programs/<id>/restart

# Delete denied (403 Forbidden)
curl -X DELETE -H "Authorization: Bearer su_..." \
  http://127.0.0.1:9002/api/v1/programs/<database-id>
```
