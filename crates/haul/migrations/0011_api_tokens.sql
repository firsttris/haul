-- API tokens for programs, one each (Settings > Integration). Only the hash is kept. The token
-- of the browser extension and haul-cnl stays in the settings (auth.api_token).
CREATE TABLE api_tokens (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    token_hash   TEXT    NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
);
