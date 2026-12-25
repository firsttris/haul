//! What the UI sees of running downloads and extractions.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use super::{phase_name, Engine};
use crate::events::{Event, ExtractProgress, ProgressItem};

impl Engine {
    pub(crate) fn set_extract_progress(
        &self,
        rel: &str,
        package_id: Option<i64>,
        percent: Option<u8>,
    ) {
        let mut map = self.extractions.progress.lock().unwrap();
        match percent {
            Some(p) => {
                map.insert(rel.to_string(), (package_id, p));
            }
            None => {
                map.remove(rel);
            }
        }
    }

    pub fn extract_progress_of(&self, rel: &str) -> Option<u8> {
        self.extractions
            .progress
            .lock()
            .unwrap()
            .get(rel)
            .map(|(_, p)| *p)
    }

    /// Whether an extraction runs in `rel` (relative to the done folder, as
    /// `files::relative` writes it), in a folder inside it, or in a folder it is inside.
    pub fn extracting_near(&self, rel: &str) -> bool {
        let within = |inner: &str, outer: &str| {
            outer.is_empty() || inner == outer || inner.starts_with(&format!("{outer}/"))
        };
        self.extractions
            .progress
            .lock()
            .unwrap()
            .keys()
            .any(|k| within(k, rel) || within(rel, k))
    }

    /// Whether any extraction runs or waits for its turn.
    pub(crate) fn extraction_running(&self) -> bool {
        !self.extractions.is_empty() || !self.extractions.progress.lock().unwrap().is_empty()
    }

    pub(super) async fn progress_loop(self: Arc<Self>) {
        let mut last: HashMap<i64, (u64, f64)> = HashMap::new();
        let mut extracted_before = false;
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            self.apply_speed(jiff::Timestamp::now());
            let snapshot: Vec<(i64, u64, i64, u8)> = {
                let active = self.active.lock().unwrap();
                active
                    .iter()
                    .map(|(id, a)| {
                        (
                            *id,
                            a.progress.done.load(Ordering::Relaxed),
                            a.progress.size.load(Ordering::Relaxed),
                            a.progress.phase.load(Ordering::Relaxed),
                        )
                    })
                    .collect()
            };
            let mut items = Vec::with_capacity(snapshot.len());
            let mut next = HashMap::new();
            let mut total = 0u64;
            for (id, done, size, phase) in snapshot {
                let (prev_done, prev_speed) = last.get(&id).copied().unwrap_or((done, 0.0));
                let delta = done.saturating_sub(prev_done) as f64;
                // Exponential moving average keeps the number readable.
                let speed = if prev_speed == 0.0 {
                    delta
                } else {
                    prev_speed * 0.6 + delta * 0.4
                };
                next.insert(id, (done, speed));
                total += speed as u64;
                items.push(ProgressItem {
                    id,
                    bytes_done: done,
                    size: (size >= 0).then_some(size as u64),
                    speed: speed as u64,
                    phase: phase_name(phase),
                });
            }
            *self.speeds.lock().unwrap() = items.iter().map(|i| (i.id, i.speed)).collect();
            let extract: Vec<ExtractProgress> = self
                .extractions
                .progress
                .lock()
                .unwrap()
                .iter()
                .map(|(path, &(package_id, percent))| ExtractProgress {
                    path: path.clone(),
                    package_id,
                    percent,
                })
                .collect();
            // Once more after the last one ended: the UI keeps the speeds of the last event.
            if !items.is_empty() || !last.is_empty() || !extract.is_empty() || extracted_before {
                self.events.send(Event::Progress {
                    items,
                    total_speed: total,
                    extract: extract.clone(),
                });
            }
            last = next;
            extracted_before = !extract.is_empty();
        }
    }

    /// Current total speed in bytes/s (sum of the last progress tick's per-download speed
    /// is kept in the UI; this is a cheap fallback for `/api/stats`).
    pub fn live_bytes(&self) -> HashMap<i64, u64> {
        let active = self.active.lock().unwrap();
        active
            .iter()
            .map(|(id, a)| (*id, a.progress.done.load(Ordering::Relaxed)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::super::engine_tests::{engine, range_server, wait_for};
    use super::super::AddLinks;
    use super::*;
    use crate::db::status;

    /// The UI shows the total speed of the last event until the next one comes.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_end_of_the_last_download_is_told_once() {
        let data = Arc::new(vec![7; 20 << 20]);
        let base = range_server(data, Arc::new(AtomicU64::new(0))).await;
        let dir = tempfile::tempdir().unwrap();
        let e = engine(dir.path()).await;
        let mut settings = e.settings();
        settings.speed_limit_kib = 1024;
        e.update_settings(settings).await.unwrap();
        let mut events = e.events.subscribe();
        let links = AddLinks {
            links: format!("{base}/file.bin"),
            start: true,
            ..Default::default()
        };
        let pkg = e.add_links(links).await.unwrap();
        let id = e.package_ids(pkg).await.unwrap()[0];
        wait_for(&e, id, status::DOWNLOADING).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        e.pause(&[id]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(3500)).await;

        let mut told = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let Event::Progress {
                items, total_speed, ..
            } = event
            {
                told.push((items.len(), total_speed));
            }
        }
        assert!(told.iter().any(|(n, speed)| *n == 1 && *speed > 0));
        assert_eq!(told.last(), Some(&(0, 0)), "{told:?}");
        assert_eq!(told.iter().filter(|(n, _)| *n == 0).count(), 1, "{told:?}");
        e.shutdown().await;
    }
}
