-- How many bytes an attempt had when the attempts last started over. Only one that gets further
-- starts them over again: a server without ranges throws away what others loaded.
ALTER TABLE downloads ADD COLUMN furthest INTEGER NOT NULL DEFAULT 0;
