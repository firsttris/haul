-- Deleted downloads whose files are not gone yet, for the next start if the server is killed before.
CREATE TABLE deleted_parts (
    download_id INTEGER PRIMARY KEY,
    -- Where the file was being copied to in its package folder.
    copy        TEXT
);
