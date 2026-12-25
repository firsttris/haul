-- The archive this file belongs to was extracted while the rest of the package still loaded.
ALTER TABLE downloads ADD COLUMN extracted INTEGER NOT NULL DEFAULT 0;
