//! What a connection does when its segment is done: load one that waits, or take over half of what
//! the slowest one still has to do. That must never harm the ones that load.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use futures::{Stream, StreamExt};
use reqwest::Response;

use super::segments::{self, Seg};
use super::transfer::{is_range_from, run_segment, Transfer};
use super::worker::{cancellable, Failure};

/// How long it waits for the first bytes.
const PATIENCE: Duration = Duration::from_secs(20);

/// An answer of the server, with its first bytes if they have been read already.
pub struct Answer {
    head: Option<Bytes>,
    resp: Response,
}

impl From<Response> for Answer {
    fn from(resp: Response) -> Self {
        Self { head: None, resp }
    }
}

impl Answer {
    pub fn stream(self) -> impl Stream<Item = reqwest::Result<Bytes>> {
        futures::stream::iter(self.head.map(Ok)).chain(self.resp.bytes_stream())
    }
}

#[derive(Default)]
pub struct Queue(Mutex<State>);

#[derive(Default)]
struct State {
    /// Segments without a connection, and whether they come from a take-over.
    waiting: Vec<(Arc<Seg>, bool)>,
    /// Connections that will still look here.
    connections: usize,
}

impl Queue {
    /// Returns the segments to start with.
    pub fn start(&self, mut segs: Vec<Arc<Seg>>, connections: usize) -> Vec<Arc<Seg>> {
        let mut state = self.0.lock().unwrap();
        let rest = segs.split_off(connections.min(segs.len()));
        state.waiting = rest.into_iter().map(|seg| (seg, false)).collect();
        state.connections = segs.len();
        segs
    }

    fn next(&self) -> Option<(Arc<Seg>, bool)> {
        self.0.lock().unwrap().waiting.pop()
    }

    /// The connection ends, unless a segment has come in meanwhile.
    fn leave(&self) -> Option<(Arc<Seg>, bool)> {
        let mut state = self.0.lock().unwrap();
        let next = state.waiting.pop();
        if next.is_none() {
            state.connections -= 1;
        }
        next
    }

    /// The connection ends and leaves its taken segment to the others, if there are any.
    fn hand_back(&self, seg: Arc<Seg>) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.connections < 2 {
            return false;
        }
        state.connections -= 1;
        state.waiting.push((seg, true));
        true
    }
}

impl Transfer {
    /// One connection: its own segment, then those that wait, then what it can take over.
    pub async fn connection(
        self: Arc<Self>,
        mut seg: Arc<Seg>,
        mut first: Option<Answer>,
    ) -> Result<(), Failure> {
        let mut taken = false;
        loop {
            match run_segment(&self, &seg, first.take()).await {
                Ok(()) => {}
                // Without the take-over this connection would not be there: the others go on, and
                // the last one tries like any other.
                Err(e) if taken && !matches!(e, Failure::Cancelled | Failure::Wait(..)) => {
                    self.fixed.store(true, Ordering::Relaxed);
                    if self.queue.hand_back(seg.clone()) {
                        return Ok(());
                    }
                    taken = false;
                    continue;
                }
                Err(e) => return Err(e),
            }
            if let Some(next) = self.queue.next() {
                (seg, taken) = next;
            } else if let Some((next, answer)) = self.take_over().await? {
                (seg, first, taken) = (next, Some(answer), true);
            } else if let Some(next) = self.queue.leave() {
                (seg, taken) = next;
            } else {
                return Ok(());
            }
        }
    }

    /// The second half of the segment with the most left. The segment is split only once bytes of
    /// that half are there.
    async fn take_over(&self) -> Result<Option<(Arc<Seg>, Answer)>, Failure> {
        let _alone = cancellable(&self.cancel, self.taking.lock()).await?;
        // A link may stand only so many requests, and a retry needs one too.
        let enough = self.taken_over.load(Ordering::Relaxed) >= self.conns;
        if enough || self.fixed.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let rests = self.segs().into_iter().filter_map(|s| Some((s.rest()?, s)));
        let Some((rest, from)) = rests.max_by_key(|(rest, _)| rest.end - rest.start) else {
            return Ok(None);
        };
        let mid = rest.start + (rest.end - rest.start) / 2;
        let answer = tokio::select! {
            answer = self.ask(mid, rest.end) => answer,
            // Faster than the server's answer: the file must not wait for that.
            () = from.reached(mid) => None,
            () = tokio::time::sleep(PATIENCE) => None,
            () = self.cancel.cancelled() => return Err(Failure::Cancelled),
        };
        let Some(answer) = answer.filter(|_| from.give_away(mid)) else {
            tracing::debug!(self.id, "no other connection for the rest");
            self.fixed.store(true, Ordering::Relaxed);
            return Ok(None);
        };
        self.taken_over.fetch_add(1, Ordering::Relaxed);
        let seg = self.split(&from, mid, rest.end).await?;
        Ok(Some((seg, answer)))
    }

    async fn ask(&self, from: u64, to: u64) -> Option<Answer> {
        let mut resp = self.source.get(from, Some(to)).send().await.ok()?;
        if !is_range_from(&resp, from) {
            return None;
        }
        let head = Some(resp.chunk().await.ok()??);
        Some(Answer { head, resp })
    }

    async fn split(&self, from: &Seg, mid: u64, end: u64) -> Result<Arc<Seg>, Failure> {
        let idx = self.segs().len() as i64;
        let seg = Arc::new(Seg::new(idx, mid, Some(end), 0));
        // What is done goes first: after a crash, a finished segment would come back as one more.
        self.persist().await?;
        self.segs.lock().unwrap().push(seg.clone());
        let mut tx = self.engine.db.begin().await?;
        sqlx::query("UPDATE segments SET \"end\" = ? WHERE download_id = ? AND idx = ?")
            .bind(mid as i64)
            .bind(self.id)
            .bind(from.idx)
            .execute(&mut *tx)
            .await?;
        segments::insert(&mut tx, self.id, &seg, Some(end)).await?;
        tx.commit().await?;
        tracing::debug!(self.id, from = from.idx, seg = idx, "takes over the rest");
        Ok(seg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_more_connections_than_allowed_and_no_segment_is_left() {
        let seg = |idx| Arc::new(Seg::new(idx, 0, Some(1), 0));
        let idx = |seg: Option<(Arc<Seg>, bool)>| seg.map(|(seg, taken)| (seg.idx, taken));
        let queue = Queue::default();
        let first = queue.start(vec![seg(0), seg(1), seg(2)], 2);
        assert_eq!(first.len(), 2);
        assert_eq!(
            (idx(queue.next()), idx(queue.next())),
            (Some((2, false)), None)
        );
        assert!(queue.hand_back(seg(3)), "the other one takes it");
        assert_eq!(idx(queue.leave()), Some((3, true)), "so that one stays");
        assert!(!queue.hand_back(seg(4)), "nobody else is there");
        assert_eq!(idx(queue.leave()), None);
    }
}
