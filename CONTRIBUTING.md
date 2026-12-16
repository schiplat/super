# Contributing to Project Super

Thank you for your interest in contributing to **Project Super** (OSS, MIT).

## Getting started

1. Fork [schiplat/super](https://github.com/schiplat/super) and clone your fork.
2. Install [Rust](https://rust.rust-lang.org/tools/install) **1.85 or newer** (stable; required for edition 2024).
3. Build: `make build` (`superd` + `super` CLI).
4. Run tests: `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`.

Docs site (optional): `make docs-serve` or `cd docs && hugo server -D --disableFastRender` (requires [Hugo Extended](https://gohugo.io/installation/) **0.163.x** and the `hextra` submodule). Open **http://localhost:1313/** — do not open `docs/public/` directly; `hugo.yaml` `baseURL` is for production builds (CI overrides it on deploy). The `docs` job in `.github/workflows/ci.yml` builds the site on every PR (Hugo pinned to `0.163.3`).

## Pull requests

- Keep changes focused; one logical change per PR.
- Update docs when you change user-visible behaviour or config.
- Ensure CI passes (clippy + tests).
- Write clear commit messages (what and why).

## Scope

This repository is the **open-source core** (`superd`, `super`, embedded Dashboard, MIT). Authentication (`auth_secret`, named `su_…` API tokens, OIDC SSO), RBAC, the operation audit log, and the dashboard are built in. Optional subscription capabilities (notifications, cgroup limits) are loaded at **runtime** from signed plugin libraries — plugin **implementations** are out of scope for most OSS PRs.

## OSS vs subscription runtime

Same `superd` binary; a subscription adds a license key and optional plugin libraries:

```
super (this repo, MIT)              subscription delivery (separate)
────────────────────────            ─────────────────────────────────
superd ── verifies ──► [license].key   signed key from your vendor
       ── dlopen ───► plugins/*.so     official plugin libraries (notify, isolation)
       ── core API ─► process control + built-in auth / RBAC / SSO / audit
       ── Dashboard ─► embedded shell   Notify pages when the notify plugin loads
```

**In scope here:** process manager, REST/WS API, embedded Dashboard, built-in authentication/RBAC/SSO/audit, plugin host (verify + dlopen + lifecycle/HTTP ABIs), `[license]` **verification** only.

**Out of scope here:** plugin implementations (`notify`, `isolation`), subscription key signing, plugin SKU catalogs.

### Dashboard

The dashboard is embedded in `superd` and is **core-only** — there is no UI plugin ABI or plugin slot bridge. Pro surfaces that remain in the commercial plugin set (Notify settings) live in the same shell and are gated by `caps.notify`. CI runs `cd dashboard && npm test` (see `dashboard/tests/router.spec.ts`).

Licensed-plugin fields in config and API are documented with a 💎 marker; see the public [Feature matrix](https://super.docs.sconts.com/docs/07-editions/feature-matrix/) on the docs site.

## Public docs vs this repo

The Hugo site under `docs/content/docs/` is **customer-facing**. Do not add contributor runbooks, internal repository boundaries, signing workflows, or “what not to publish” checklists there — keep those in this file or in the private plugins repository.

When updating public docs:

- Describe OSS and licensed **runtime behaviour** only (what users configure and what `superd` does).
- Use vendor-neutral wording: “subscription delivery package”, “your vendor”, “authorized plugin libraries”.
- Do not link to or name private repositories, signing tools, or internal monorepo paths.
- Use the 💎 marker only for fields that require a verified subscription at runtime.

Before opening a PR that touches docs or license-related code, confirm the change does not require documenting private trees or issuance policy internals.

## License trust anchor (OSS-friendly)

`common/keys/root.public.key` is the **root Ed25519 public key** embedded at compile time. Every license carries a signing-key certificate signed by that root, so rotating a signing key does **not** require an OSS rebuild. The root key is public material; the corresponding private key is held offline by the maintainers and never enters this repository.

- Ordinary `make build` / PR CI work offline with the committed root key.
- Release builds need no Manager credentials.
- Do not commit private keys, certificates, or issued licenses.

## Questions

Open a [GitHub Discussion](https://github.com/schiplat/super/discussions) or an issue for design questions before large refactors.
