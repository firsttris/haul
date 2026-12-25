-- Events whose scripts still have to run, so that a restart does not lose them. An event leaves
-- the table right before its scripts start (scripts/waiting.rs).
CREATE TABLE script_events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    -- The JSON the script gets.
    payload    TEXT    NOT NULL,
    -- The folder it runs in.
    cwd        TEXT    NOT NULL,
    timeout_ms INTEGER NOT NULL
);
