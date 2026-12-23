-- Extraction settings a package brings along; NULL follows the setting of the same name.
ALTER TABLE packages ADD COLUMN auto_extract INTEGER;
ALTER TABLE packages ADD COLUMN delete_archives INTEGER;
ALTER TABLE packages ADD COLUMN remove_archive_downloads INTEGER;
ALTER TABLE packages ADD COLUMN ask_archive_password INTEGER;
