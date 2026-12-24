-- The place of a package in the queue, once someone moved it; without one its id counts.
ALTER TABLE packages ADD COLUMN position INTEGER;
