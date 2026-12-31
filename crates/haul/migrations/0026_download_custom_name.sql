-- The name the user gave a file that was not finished yet, without the ending. Apart from `name`, which
-- is the hoster's and may still change.
ALTER TABLE downloads ADD COLUMN custom_name TEXT;
-- The hoster's name of a finished file that got another one: `name` is the file's on the disk.
ALTER TABLE downloads ADD COLUMN original_name TEXT;
