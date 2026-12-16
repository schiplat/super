-- Token purpose separates local multi-user sign-in credentials from automation
-- credentials. When SSO is not configured, a `personal` token is a person's
-- login credential (name = identity shown in the UI and audit log); a live
-- personal token's name must be unique. `automation` is the default so
-- existing tokens keep their meaning (CLI / CI).

ALTER TABLE api_tokens ADD COLUMN purpose TEXT NOT NULL DEFAULT 'automation';

CREATE UNIQUE INDEX IF NOT EXISTS api_tokens_personal_name
    ON api_tokens(name)
    WHERE revoked_at IS NULL AND purpose = 'personal';
