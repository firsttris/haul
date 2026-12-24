-- Finished downloads are counted per quarter of an hour now, so that a day can be the viewer's.
-- The rows so far hold a whole UTC day at its midnight: at noon they stay on their date for
-- viewers west of UTC too.
UPDATE finished_days SET day = day + 43200000 WHERE day % 86400000 = 0;
