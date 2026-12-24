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
        let mut map = self.extracting.lock().unwrap();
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
        self.extracting.lock().unwrap().get(rel).map(|(_, p)| *p)
    }

    /// Whether an extraction runs in `rel` (relative to the done folder, as
    /// `files::relative` writes it), in a folder inside it, or in a folder it is inside.
    pub fn extracting_near(&self, rel: &str) -> bool {
        let within = |inner: &str, outer: &str| {
            outer.is_empty() || inner == outer || inner.starts_with(&format!("{outer}/"))
        };
        self.extracting
            .lock()
            .unwrap()
            .keys()
            .any(|k| within(k, rel) || within(rel, k))
    }

    /// Whether any extraction runs.
    pub(crate) fn extraction_running(&self) -> bool {
        !self.extracting.lock().unwrap().is_empty()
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
            last = next;
            let extract: Vec<ExtractProgress> = self
                .extracting
                .lock()
                .unwrap()
                .iter()
                .map(|(path, &(package_id, percent))| ExtractProgress {
                    path: path.clone(),
                    package_id,
                    percent,
                })
                .collect();
            if !items.is_empty() || !last.is_empty() || !extract.is_empty() || extracted_before {
                self.events.send(Event::Progress {
                    items,
                    total_speed: total,
                    extract: extract.clone(),
                });
            }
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
