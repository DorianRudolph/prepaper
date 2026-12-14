-- Additive, so existing schema-17 installations keep their accounts.
-- Private key material never leaves the user's authenticator.
CREATE TABLE IF NOT EXISTS passkeys (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id       INTEGER NOT NULL REFERENCES local_accounts(user_id) ON DELETE CASCADE,
    user_handle   BLOB NOT NULL CHECK(length(user_handle) = 16),
    credential_id BLOB NOT NULL UNIQUE,
    credential    TEXT NOT NULL,
    label         TEXT NOT NULL,
    created_at    INTEGER NOT NULL,
    last_used_at  INTEGER
);
CREATE INDEX IF NOT EXISTS passkeys_user ON passkeys(user_id);
