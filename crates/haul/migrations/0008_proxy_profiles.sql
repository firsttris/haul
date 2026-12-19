-- Named outbound proxies (Settings > Proxies). The password is encrypted like account secrets.
CREATE TABLE proxies (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT    NOT NULL UNIQUE,
    url        TEXT    NOT NULL,
    username   TEXT,
    password   TEXT,
    created_at INTEGER NOT NULL
);
-- The route of a package: NULL goes out directly, else the id of a proxy profile. No foreign
-- key on purpose: deleting a profile must not turn its packages into direct downloads.
ALTER TABLE packages ADD COLUMN proxy_id INTEGER;
-- Login cookies of an account per proxy profile (hosters often tie them to the IP). The
-- direct session stays in accounts.session.
CREATE TABLE account_sessions (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    proxy_id   INTEGER NOT NULL,
    session    TEXT    NOT NULL,
    PRIMARY KEY (account_id, proxy_id)
);
