-- Post-processing scripts: executable files in <config>/scripts. The files are the source of
-- truth; this table only holds what the settings page chooses for them (never a command line).
CREATE TABLE scripts (
    name    TEXT    PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 0,
    -- The events it listens to, comma separated (download.finished, package.finished, ...).
    events  TEXT    NOT NULL DEFAULT ''
);
-- The last runs of each script, newest kept (see scripts/mod.rs). `outcome`: ok, failed
-- (non-zero exit), timeout or error (could not be started).
CREATE TABLE script_runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    script      TEXT    NOT NULL,
    event       TEXT    NOT NULL,
    started_at  INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    outcome     TEXT    NOT NULL,
    exit_code   INTEGER,
    output      TEXT    NOT NULL DEFAULT '',
    test        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX script_runs_script ON script_runs(script, id);
-- When package.finished last fired for a package: the finish time of its newest file then. It
-- fires again only for files that finished later (engine/extract.rs).
ALTER TABLE packages ADD COLUMN finished_notified INTEGER;
