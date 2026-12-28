-- The order in which multihoster accounts are asked, set by the user; NULL: not ordered yet.
ALTER TABLE accounts ADD COLUMN priority INTEGER;
