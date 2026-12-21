-- What finished per day (UTC, start of the day in ms): the start page's bars for the last days.
-- Kept apart from `downloads`, so clearing finished downloads keeps the history.
CREATE TABLE finished_days (
    day   INTEGER PRIMARY KEY,
    files INTEGER NOT NULL DEFAULT 0,
    bytes INTEGER NOT NULL DEFAULT 0
);
INSERT INTO finished_days(day, files, bytes)
SELECT finished_at - finished_at % 86400000, COUNT(*), COALESCE(SUM(size), 0)
FROM downloads WHERE status = 'finished' AND finished_at IS NOT NULL
GROUP BY finished_at - finished_at % 86400000;
