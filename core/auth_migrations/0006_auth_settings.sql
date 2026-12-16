-- Auth settings live in auth.db (previously the security plugin's
-- data/auth_settings.json). `auth_secret_disabled` retires the static
-- break-glass secret from login once at least one Admin API token exists.
-- The invariant "disabled && no active Admin token -> auto re-enable" is
-- enforced on every status/auth read, so the instance can never lock itself
-- out of its own break-glass credential.

CREATE TABLE IF NOT EXISTS auth_settings (
    id                   INTEGER PRIMARY KEY CHECK (id = 1),
    auth_secret_disabled INTEGER NOT NULL DEFAULT 0,
    updated_at           INTEGER NOT NULL DEFAULT 0
);
