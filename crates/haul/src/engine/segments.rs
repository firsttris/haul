//! The ranges of one download: planned, saved for a resume, and shortened when another
//! connection takes over the rest (`take_over.rs`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::worker::Failure;
use super::Engine;
use crate::db::Segment;

const MIN_SEGMENT: u64 = 4 * 1024 * 1024;

/// Where a segment ends and how far its bytes are spoken for.
struct Range {
    /// Exclusive; `None` when the size is unknown. Moves down when another connection takes over
    /// the rest.
    end: Option<u64>,
    /// Up to here the segment writes the bytes itself, those on their way to the disk included.
    claimed: u64,
}

pub struct Seg {
    pub idx: i64,
    start: u64,
    range: Mutex<Range>,
    /// Bytes written (live, for the UI).
    pub done: AtomicU64,
    /// Bytes flushed to the OS; this is what gets persisted for resume.
    pub safe: AtomicU64,
}

impl Seg {
    pub fn new(idx: i64, start: u64, end: Option<u64>, done: u64) -> Self {
        let claimed = start + done;
        Self {
            idx,
            start,
            range: Mutex::new(Range { end, claimed }),
            done: AtomicU64::new(done),
            safe: AtomicU64::new(done),
        }
    }

    pub fn stored(s: &Segment) -> Self {
        let end = s.end.map(|e| e as u64);
        Self::new(s.idx, s.start as u64, end, s.done as u64)
    }

    /// Where in the file it goes on.
    pub fn pos(&self) -> u64 {
        self.start + self.done.load(Ordering::Relaxed)
    }

    pub fn end(&self) -> Option<u64> {
        self.range.lock().unwrap().end
    }

    pub fn is_done(&self) -> bool {
        self.end().is_some_and(|end| self.pos() >= end)
    }

    /// Before a new request: what was claimed and not written is open again.
    pub fn restart(&self) -> (u64, Option<u64>) {
        let mut range = self.range.lock().unwrap();
        range.claimed = self.pos();
        (range.claimed, range.end)
    }

    /// How many of the next `len` bytes are the segment's to write.
    pub fn claim(&self, len: usize) -> usize {
        let mut range = self.range.lock().unwrap();
        let left = range.end.map_or(u64::MAX, |e| e - range.claimed.min(e));
        let mine = (len as u64).min(left);
        range.claimed += mine;
        mine as usize
    }

    /// What is still to load, if it is enough for two connections.
    pub fn rest(&self) -> Option<std::ops::Range<u64>> {
        let range = self.range.lock().unwrap();
        let end = range.end?;
        (end.saturating_sub(range.claimed) >= 2 * MIN_SEGMENT).then_some(range.claimed..end)
    }

    /// Returns once it has come as far as `mid`.
    pub async fn reached(&self, mid: u64) {
        while self.range.lock().unwrap().claimed <= mid {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Ends the segment at `mid`, unless it has come that far meanwhile.
    pub fn give_away(&self, mid: u64) -> bool {
        let mut range = self.range.lock().unwrap();
        if range.claimed > mid {
            return false;
        }
        range.end = Some(mid);
        true
    }
}

/// What was loaded no longer counts.
pub async fn forget(db: &sqlx::SqlitePool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM segments WHERE download_id = ?")
        .bind(id)
        .execute(db)
        .await
        .map(|_| ())
}

/// Plans a fresh download, whose old plan is forgotten, and saves the plan.
pub async fn plan(
    engine: &Engine,
    id: i64,
    total: Option<u64>,
    ranges: bool,
    conns: u64,
) -> Result<Vec<Arc<Seg>>, Failure> {
    let mut tx = engine.db.begin().await?;
    let mut segs = Vec::new();
    for (idx, (start, end)) in plan_segments(total, ranges, conns).into_iter().enumerate() {
        let seg = Seg::new(idx as i64, start, end, 0);
        insert(&mut tx, id, &seg, end).await?;
        segs.push(Arc::new(seg));
    }
    tx.commit().await?;
    Ok(segs)
}

pub async fn insert(
    tx: &mut sqlx::SqliteConnection,
    id: i64,
    seg: &Seg,
    end: Option<u64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO segments(download_id, idx, start, \"end\", done) VALUES(?, ?, ?, ?, 0)",
    )
    .bind(id)
    .bind(seg.idx)
    .bind(seg.start as i64)
    .bind(end.map(|e| e as i64))
    .execute(tx)
    .await
    .map(|_| ())
}

/// Splits `total` bytes into up to `conns` ranges of at least `MIN_SEGMENT`.
fn plan_segments(total: Option<u64>, ranges: bool, conns: u64) -> Vec<(u64, Option<u64>)> {
    match total {
        Some(t) if ranges && t > 0 => {
            let n = conns.min(t / MIN_SEGMENT).max(1);
            let size = t / n;
            (0..n)
                .map(|i| {
                    let start = i * size;
                    let end = if i == n - 1 { t } else { start + size };
                    (start, Some(end))
                })
                .collect()
        }
        _ => vec![(0, total)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_segment_gives_away_only_what_it_has_not_claimed() {
        let mib = 1024 * 1024;
        let seg = Seg::new(0, 0, Some(16 * mib), 0);
        assert_eq!(seg.claim(mib as usize), mib as usize);
        assert_eq!(seg.rest(), Some(mib..16 * mib));
        // It has come further than the other one thought.
        assert!(!seg.give_away(mib - 1));
        assert!(seg.give_away(mib + 5));
        assert_eq!(seg.claim(100), 5);
        assert_eq!(seg.claim(100), 0);
        assert!(!seg.is_done(), "claimed is not written");
        assert_eq!(seg.rest(), None);
        // A failed write: its bytes are open again, up to the new end.
        assert_eq!(seg.restart(), (0, Some(mib + 5)));
        assert_eq!(seg.claim(2 * mib as usize), mib as usize + 5);
        assert_eq!(Seg::new(0, 7, None, 0).claim(100), 100);
    }

    #[test]
    fn plans() {
        assert_eq!(plan_segments(None, false, 4), vec![(0, None)]);
        assert_eq!(plan_segments(Some(1000), true, 4), vec![(0, Some(1000))]);
        let p = plan_segments(Some(40 * 1024 * 1024 + 3), true, 4);
        assert_eq!(p.len(), 4);
        assert_eq!(p[0].0, 0);
        assert_eq!(p[3].1, Some(40 * 1024 * 1024 + 3));
        for w in p.windows(2) {
            assert_eq!(w[0].1, Some(w[1].0));
        }
    }
}
