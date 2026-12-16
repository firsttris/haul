-- What fetches a download: 'video' goes to yt-dlp, 'file' the usual way; NULL until a link
-- without a hoster plugin was looked at (engine/video.rs).
ALTER TABLE downloads ADD COLUMN kind TEXT;
