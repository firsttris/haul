-- Something was extracted already, also if the extraction failed later on.
ALTER TABLE packages ADD COLUMN extracted INTEGER NOT NULL DEFAULT 0;
UPDATE packages SET extracted = 1 WHERE extract = 'done';
