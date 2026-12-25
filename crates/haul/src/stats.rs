//! The figures of the start page: active slots, the queue, what finished today and on the days
//! before, premium traffic and free space.

use std::path::Path;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::api::{ApiResult, App};
use crate::db::{status, Db};
use crate::util::now_ms;

const DAY_MS: i64 = 86_400_000;
/// Finished downloads are counted per quarter of an hour: every time zone's day starts at one.
const SLOT_MS: i64 = 15 * 60_000;
/// How many days the bars of the start page show, today included.
const DAYS: i64 = 14;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Storage {
    label: String,
    path: String,
    total: u64,
    free: u64,
}

fn disk_usage(label: &str, path: &Path) -> Option<Storage> {
    let space = crate::disk::space(path)?;
    Some(Storage {
        label: label.into(),
        path: path.display().to_string(),
        total: space.total,
        free: space.free,
    })
}

/// The disks of the unfinished and the finished downloads; one entry if they share one.
fn storage(tmp: &Path, done: &Path) -> Vec<Storage> {
    let device = |p: &Path| crate::disk::space(p).map(|s| s.device);
    if device(tmp).is_some() && device(tmp) == device(done) {
        let shared = disk_usage("both", tmp).map(|s| Storage {
            path: format!("{} · {}", tmp.display(), done.display()),
            ..s
        });
        return shared.into_iter().collect();
    }
    [("tmp", tmp), ("fertig", done)]
        .iter()
        .filter_map(|(label, path)| disk_usage(label, path))
        .collect()
}

/// What finished on one day of the viewer; `day` is that date's midnight in UTC, in ms.
#[derive(Serialize, Debug, PartialEq, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct FinishedDay {
    pub day: i64,
    pub files: i64,
    pub bytes: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    active: usize,
    slots: u32,
    connections_per_file: u32,
    queued: i64,
    /// The links in the queue that are not finished, and those in the Linksammler: what the UI's
    /// menu shows on every page.
    queue_links: i64,
    collector_links: i64,
    queued_bytes: i64,
    finished_today: i64,
    finished_today_bytes: i64,
    /// The last `DAYS` days, oldest first, today last; days without downloads count 0.
    finished_days: Vec<FinishedDay>,
    /// The limit that holds now, and whether it is the slow one.
    speed_limit_kib: u32,
    slow: bool,
    storage: Vec<Storage>,
    premium: Vec<PremiumSummary>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PremiumSummary {
    plugin_id: String,
    traffic_left: Option<i64>,
    valid_until: Option<i64>,
}

/// Counts a finished download. The column is called `day` because rows from before the slots
/// hold a whole UTC day, at its noon (`0014_finished_slots.sql`).
pub async fn count_finished(db: &Db, at: i64, bytes: i64) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO finished_days(day, files, bytes) VALUES (?, 1, ?)
         ON CONFLICT(day) DO UPDATE SET files = files + 1, bytes = bytes + excluded.bytes",
    )
    .bind(at - at.rem_euclid(SLOT_MS))
    .bind(bytes)
    .execute(db)
    .await?;
    Ok(())
}

/// The last `DAYS` days up to the day of `now`, oldest first, with 0 for days without downloads.
/// `offset`: how far the viewer's clock is ahead of UTC now, in ms. Around a clock change, what
/// finished within an hour of midnight can count for the neighbouring day: good enough for bars.
pub async fn finished_days(db: &Db, now: i64, offset: i64) -> sqlx::Result<Vec<FinishedDay>> {
    let local = now + offset;
    let today = local - local.rem_euclid(DAY_MS);
    let first = today - (DAYS - 1) * DAY_MS;
    let rows: Vec<FinishedDay> = sqlx::query_as(
        "SELECT (day + ?1) / ?2 * ?2 AS day, SUM(files) AS files, SUM(bytes) AS bytes
         FROM finished_days WHERE day + ?1 >= ?3 AND day + ?1 < ?4 GROUP BY 1",
    )
    .bind(offset)
    .bind(DAY_MS)
    .bind(first)
    .bind(today + DAY_MS)
    .fetch_all(db)
    .await?;
    Ok((0..DAYS)
        .map(|i| first + i * DAY_MS)
        .map(|day| {
            rows.iter().find(|r| r.day == day).map_or(
                FinishedDay {
                    day,
                    files: 0,
                    bytes: 0,
                },
                |r| FinishedDay { ..*r },
            )
        })
        .collect())
}

/// The unfinished links in the queue, and all in the Linksammler.
async fn link_counts(db: &Db) -> sqlx::Result<(i64, i64)> {
    sqlx::query_as(
        "SELECT COUNT(*) FILTER (WHERE p.collector = 0 AND d.status != ?),
                COUNT(*) FILTER (WHERE p.collector = 1)
         FROM downloads d JOIN packages p ON p.id = d.package_id",
    )
    .bind(status::FINISHED)
    .fetch_one(db)
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsQuery {
    /// Minutes the viewer's clock is ahead of UTC: their day decides what finished "today".
    #[serde(default)]
    utc_offset: i64,
}

pub async fn stats(
    State(app): State<Arc<App>>,
    Query(q): Query<StatsQuery>,
) -> ApiResult<Json<Stats>> {
    let db = &app.engine.db;
    let settings = app.engine.settings();
    let (slow, speed_limit_kib) = app.engine.speed_now();
    let (queued, queued_bytes): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(size - bytes_done), 0) FROM downloads WHERE status = ?",
    )
    .bind(status::QUEUED)
    .fetch_one(db)
    .await?;
    let (queue_links, collector_links) = link_counts(db).await?;
    // No clock is further than 14 hours from UTC.
    let offset = q.utc_offset.clamp(-14 * 60, 14 * 60) * 60_000;
    let finished_days = finished_days(db, now_ms(), offset).await?;
    let today = finished_days.last().map_or((0, 0), |d| (d.files, d.bytes));
    let premium: Vec<(String, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT plugin_id, SUM(traffic_left), MAX(valid_until) FROM accounts
         WHERE enabled = 1 AND status = 'valid' GROUP BY plugin_id",
    )
    .fetch_all(db)
    .await?;
    let cfg = &app.engine.cfg;
    // statvfs can hang on a network drive that went away: not on the async runtime.
    let (tmp, done) = (cfg.tmp_dir.clone(), app.engine.done_dir());
    let storage = tokio::task::spawn_blocking(move || storage(&tmp, &done)).await?;
    Ok(Json(Stats {
        active: app.engine.busy_slots(),
        slots: settings.max_parallel,
        connections_per_file: settings.connections_per_file,
        queued,
        queue_links,
        collector_links,
        queued_bytes,
        finished_today: today.0,
        finished_today_bytes: today.1,
        finished_days,
        speed_limit_kib,
        slow,
        storage,
        premium: premium
            .into_iter()
            .map(|(plugin_id, traffic_left, valid_until)| PremiumSummary {
                plugin_id,
                traffic_left,
                valid_until,
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::connect(&dir.path().join("haul.db"))
            .await
            .unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn days_are_counted_and_gaps_filled() {
        let (_dir, db) = db().await;
        let now = 100 * DAY_MS + 5_000;
        count_finished(&db, now, 10).await.unwrap();
        count_finished(&db, now - 1_000, 5).await.unwrap();
        count_finished(&db, now - 2 * DAY_MS, 7).await.unwrap();
        // Before the window: not shown
        count_finished(&db, now - DAYS * DAY_MS, 1).await.unwrap();

        let days = finished_days(&db, now, 0).await.unwrap();
        assert_eq!(days.len(), DAYS as usize);
        assert_eq!(days[0].day, 100 * DAY_MS - (DAYS - 1) * DAY_MS);
        assert_eq!(
            days[13],
            FinishedDay {
                day: 100 * DAY_MS,
                files: 2,
                bytes: 15
            }
        );
        assert_eq!(
            days[12],
            FinishedDay {
                day: 99 * DAY_MS,
                files: 0,
                bytes: 0
            }
        );
        assert_eq!(
            days[11],
            FinishedDay {
                day: 98 * DAY_MS,
                files: 1,
                bytes: 7
            }
        );
        assert_eq!(days.iter().map(|d| d.files).sum::<i64>(), 3);
    }

    #[tokio::test]
    async fn links_are_counted_per_list() {
        let (_dir, db) = db().await;
        assert_eq!(link_counts(&db).await.unwrap(), (0, 0));
        sqlx::raw_sql(
            "INSERT INTO packages(id, name, target_dir, source, collector, created_at)
             VALUES (1, 'a', 'a', 'manual', 0, 0), (2, 'b', 'b', 'manual', 1, 0);
             INSERT INTO downloads(package_id, url, status, name, created_at)
             VALUES (1, 'u', 'finished', 'n', 0), (1, 'u', 'failed', 'n', 0),
                    (1, 'u', 'queued', 'n', 0), (2, 'u', 'collected', 'n', 0),
                    (2, 'u', 'collected', 'n', 0), (2, 'u', 'crawling', 'n', 0)",
        )
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(link_counts(&db).await.unwrap(), (2, 3));
    }

    #[tokio::test]
    async fn clearing_finished_downloads_keeps_the_days() {
        let (_dir, db) = db().await;
        count_finished(&db, 5 * DAY_MS, 3).await.unwrap();
        sqlx::query("DELETE FROM downloads")
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(
            finished_days(&db, 5 * DAY_MS, 0).await.unwrap()[13].files,
            1
        );
    }

    #[tokio::test]
    async fn the_day_is_the_viewers() {
        let (_dir, db) = db().await;
        const HOUR: i64 = 3_600_000;
        // 23:30 UTC is 00:30 of the next day in Berlin (+1) and 18:30 in New York (-5).
        let at = 100 * DAY_MS + 23 * HOUR + HOUR / 2;
        count_finished(&db, at, 10).await.unwrap();
        count_finished(&db, at - HOUR, 5).await.unwrap();

        let berlin = finished_days(&db, at, HOUR).await.unwrap();
        assert_eq!(berlin[13].day, 101 * DAY_MS);
        assert_eq!((berlin[13].files, berlin[13].bytes), (1, 10));
        assert_eq!((berlin[12].files, berlin[12].bytes), (1, 5));
        let new_york = finished_days(&db, at, -5 * HOUR).await.unwrap();
        assert_eq!(new_york[13].day, 100 * DAY_MS);
        assert_eq!(new_york[13].files, 2);
    }

    #[tokio::test]
    async fn rows_from_before_the_slots_stay_on_their_date() {
        let (_dir, db) = db().await;
        const HOUR: i64 = 3_600_000;
        // The version before counted per UTC day.
        sqlx::query("INSERT INTO finished_days(day, files, bytes) VALUES (?, 3, 30)")
            .bind(100 * DAY_MS)
            .execute(&db)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../migrations/0014_finished_slots.sql"))
            .execute(&db)
            .await
            .unwrap();
        for offset in [-11, -5, 0, 2, 11] {
            let now = 100 * DAY_MS + 12 * HOUR;
            let days = finished_days(&db, now, offset * HOUR).await.unwrap();
            assert_eq!(days[13].day, 100 * DAY_MS);
            assert_eq!(days[13].files, 3, "{offset} h");
        }
    }

    #[test]
    fn a_shared_disk_is_listed_once() {
        let dir = tempfile::tempdir().unwrap();
        let (tmp, done) = (dir.path().join("tmp"), dir.path().join("done"));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::create_dir_all(&done).unwrap();
        let disks = storage(&tmp, &done);
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].label, "both");
        assert!(disks[0].path.contains("tmp") && disks[0].path.contains("done"));
    }
}
