-- When the last extraction ended: a finished package stays on the list for the set days after it, too.
ALTER TABLE packages ADD COLUMN extract_ended_at INTEGER;
