-- What the program that sent a package (packages.source) says about it: a category to tell its
-- packages apart by, and its own id for the package. Neither is unique nor used by Haul itself.
ALTER TABLE packages ADD COLUMN category TEXT;
ALTER TABLE packages ADD COLUMN external_id TEXT;
