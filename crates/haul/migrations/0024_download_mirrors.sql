-- Other links for the same file (same name and size in one package): tried when the main link
-- is limited or fails. `hold`: links wait until the check that finds mirrors has run.
CREATE TABLE download_mirrors (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    download_id INTEGER NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    url         TEXT    NOT NULL,
    plugin_id   TEXT,
    online      TEXT    NOT NULL DEFAULT 'unknown'
);
CREATE INDEX download_mirrors_download ON download_mirrors(download_id);
ALTER TABLE downloads ADD COLUMN hold INTEGER NOT NULL DEFAULT 0;
