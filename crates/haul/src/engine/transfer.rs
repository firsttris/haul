//! The transfer of one download over several connections: each loads its own range of the file,
//! and one that is done takes over half of what the slowest still has to do.

use std::io::SeekFrom;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use reqwest::header::CONTENT_RANGE;
use reqwest::{Response, StatusCode};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::place::if_it_can;
use super::segments::Seg;
use super::take_over::{Answer, Queue};
use super::worker::{cancellable, http_failure, net_failure, Failure, Source};
use super::{Engine, Progress};

const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The network brings 8 to 16 KiB at a time, and each write is a trip to another thread. Per
/// connection, so not larger than it helps.
const WRITE_BUFFER: usize = 256 * 1024;
/// How often the progress is saved. Not more often: each time the disk has to write everything.
const PERSIST_EVERY: Duration = Duration::from_secs(10);
const FLUSH_BYTES: u64 = 8 * 1024 * 1024;
const SEGMENT_RETRIES: u32 = 3;
/// A connection that brought this much before it broke off is no failed attempt: a large file on
/// a shaky server would use them all up, however far it has come.
pub const GOT_ON: u64 = 1024 * 1024;

/// What the connections of a download share.
pub struct Transfer {
    pub id: i64,
    pub engine: Arc<Engine>,
    pub source: Arc<Source>,
    pub path: PathBuf,
    pub segs: Mutex<Vec<Arc<Seg>>>,
    /// No more connections than this at once.
    pub conns: usize,
    pub queue: Queue,
    /// One connection takes over at a time, so two do not ask for the same bytes.
    pub taking: tokio::sync::Mutex<()>,
    /// Nothing is taken over any more: the server has refused a connection.
    pub fixed: AtomicBool,
    /// How often one has taken over.
    pub taken_over: AtomicUsize,
    pub progress: Arc<Progress>,
    pub cancel: CancellationToken,
    pub ranges: bool,
    /// The file at `path`, to have what was written on the disk before it is saved as done.
    pub file: Arc<std::fs::File>,
    /// Some of what was written may never reach the disk: no progress is saved any more.
    pub sync_failed: AtomicBool,
    #[cfg(test)]
    pub faked_sync_error: Option<std::io::ErrorKind>,
    /// Encrypted by the hoster (mega.nz): decrypted at each byte's position in the file.
    pub decrypt: Option<Arc<super::crypt::Decrypt>>,
}

impl Transfer {
    pub fn segs(&self) -> Vec<Arc<Seg>> {
        self.segs.lock().unwrap().clone()
    }

    pub fn written(&self) -> u64 {
        let done = |s: &Arc<Seg>| s.done.load(Ordering::Relaxed);
        self.segs.lock().unwrap().iter().map(done).sum()
    }

    /// Loads what is missing and returns why it stopped before the end, if it did. `first`: an
    /// answer that is already there, for the first segment.
    pub async fn run(
        self: &Arc<Self>,
        mut first: Option<Response>,
    ) -> Result<Option<Failure>, Failure> {
        let mut set = JoinSet::new();
        let missing = self.segs().into_iter().filter(|s| !s.is_done());
        // After a crash there can be more of them than connections.
        for seg in self.queue.start(missing.collect(), self.conns) {
            let (transfer, first) = (self.clone(), first.take().map(Answer::from));
            set.spawn(async move { transfer.connection(seg, first).await });
        }
        let mut failure: Option<Failure> = None;
        let mut persist = tokio::time::interval(PERSIST_EVERY);
        persist.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                joined = set.join_next() => match joined {
                    None => break,
                    Some(Ok(Ok(()))) => {}
                    Some(Ok(Err(f))) => {
                        self.cancel.cancel();
                        if failure.is_none() || matches!(failure, Some(Failure::Cancelled)) {
                            failure = Some(f);
                        }
                    }
                    Some(Err(e)) => {
                        self.cancel.cancel();
                        failure.get_or_insert(Failure::Retry(crate::msg!("server_download_internalError", error = e)));
                    }
                },
                _ = persist.tick() => {
                    match self.persist().await {
                        Err(f) if self.lost_on_disk() => {
                            self.cancel.cancel();
                            failure.get_or_insert(f);
                        }
                        // The database may answer again the next time.
                        _ => {}
                    }
                }
            }
        }
        if !self.lost_on_disk() {
            self.persist().await?;
        }
        Ok(failure)
    }

    /// Saves how far the segments are, once those bytes are on the disk: after a power cut, a
    /// download that goes on behind what the disk has would leave a hole in the file.
    pub async fn persist(&self) -> Result<(), Failure> {
        let segs = self.segs();
        let safe = segs.iter().map(|s| (s.idx, s.safe.load(Ordering::Relaxed)));
        let safe: Vec<(i64, u64)> = safe.collect();
        self.sync().await?;
        let mut tx = self.engine.db.begin().await?;
        for (idx, done) in &safe {
            sqlx::query("UPDATE segments SET done = ? WHERE download_id = ? AND idx = ?")
                .bind(*done as i64)
                .bind(self.id)
                .bind(idx)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE downloads SET bytes_done = ? WHERE id = ?")
            .bind(safe.iter().map(|(_, done)| *done as i64).sum::<i64>())
            .bind(self.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    fn lost_on_disk(&self) -> bool {
        self.sync_failed.load(Ordering::Relaxed)
    }

    /// After an error, the next sync succeeds although the bytes are gone, so the first one counts.
    async fn sync(&self) -> Result<(), Failure> {
        let file = self.file.clone();
        let synced = tokio::task::spawn_blocking(move || file.sync_data()).await;
        let synced = synced.unwrap_or_else(|e| Err(std::io::Error::other(e)));
        #[cfg(test)]
        let synced = self
            .faked_sync_error
            .map_or(synced, |kind| Err(kind.into()));
        if_it_can(synced).map_err(|e| {
            self.sync_failed.store(true, Ordering::Relaxed);
            e.into()
        })
    }

    /// A write failed. It may be an earlier one, whose bytes are counted already: only those up
    /// to the last flush are in the file, and the segment goes on from there.
    fn lost(&self, seg: &Seg, e: std::io::Error) -> Failure {
        let safe = seg.safe.load(Ordering::Relaxed);
        let done = seg.done.swap(safe, Ordering::Relaxed);
        self.progress.done.fetch_sub(done - safe, Ordering::Relaxed);
        e.into()
    }
}

/// Counts a segment as transferring while it lives.
struct Transferring(Arc<Progress>);

impl Transferring {
    fn new(progress: &Arc<Progress>) -> Self {
        progress.transferring.fetch_add(1, Ordering::SeqCst);
        Self(progress.clone())
    }
}

impl Drop for Transferring {
    fn drop(&mut self) {
        self.0.transferring.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How long a segment the server refused waits before asking again, while another one loads.
const BUSY_WAIT: Duration = Duration::from_secs(3);
/// How long a refused segment waits for the answer of the connection the server serves: the
/// refusal often arrives first, and that segment only counts as loading once its answer is there.
const BUSY_GRACE: Duration = Duration::from_millis(500);

/// Whether another segment of this download loads, asked after the server refused one (429/503).
async fn other_segment_loads(ctx: &Transfer) -> Result<bool, Failure> {
    if ctx.progress.loads() {
        return Ok(true);
    }
    cancellable(&ctx.cancel, tokio::time::sleep(BUSY_GRACE)).await?;
    Ok(ctx.progress.loads())
}

pub async fn run_segment(
    ctx: &Transfer,
    seg: &Seg,
    mut first: Option<Answer>,
) -> Result<(), Failure> {
    let file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&ctx.path)
        .await?;
    let mut file = BufWriter::with_capacity(WRITE_BUFFER, file);
    let mut attempt = 0;
    loop {
        if seg.is_done() {
            return Ok(());
        }
        let (pos, end) = seg.restart();
        let resp = match first.take() {
            Some(r) => Ok(r),
            None => {
                let r = cancellable(&ctx.cancel, ctx.source.get(pos, end).send())
                    .await?
                    .map_err(|e| net_failure(e, ctx.source.proxy.as_deref()));
                match r {
                    Ok(r) if is_range_from(&r, pos) => Ok(r.into()),
                    // Too many connections (429/503) while another segment loads: the server
                    // allows fewer than planned (free downloads often one). Wait for a free
                    // slot instead of failing the download, whose direct link may have cost a
                    // captcha; the segments then load one after the other. Refused while none
                    // loads: the segment retry below.
                    Ok(r) if matches!(r.status().as_u16(), 429 | 503) => {
                        let status = r.status();
                        drop(r);
                        ctx.fixed.store(true, Ordering::Relaxed);
                        if other_segment_loads(ctx).await? {
                            tracing::debug!(
                                seg = seg.idx,
                                "server refused another connection, waiting for a free one"
                            );
                            cancellable(&ctx.cancel, tokio::time::sleep(BUSY_WAIT)).await?;
                            continue;
                        }
                        Err(http_failure(status))
                    }
                    Ok(r) if r.status().is_success() => {
                        Err(Failure::Retry(crate::msg!("server_download_rangeIgnored")))
                    }
                    // A network error: the segment retry below. Anything else (403: link
                    // expired, 404) ends the download now.
                    Ok(r) => return Err(http_failure(r.status())),
                    Err(e) => Err(e),
                }
            }
        };
        let err = match resp {
            Err(e) => e,
            Ok(resp) => {
                file.seek(SeekFrom::Start(pos)).await?;
                let busy = Transferring::new(&ctx.progress);
                let result = pump(ctx, seg, resp, &mut file).await;
                drop(busy);
                file.flush().await.map_err(|e| ctx.lost(seg, e))?;
                seg.safe
                    .store(seg.done.load(Ordering::Relaxed), Ordering::Relaxed);
                if seg.pos().saturating_sub(pos) >= GOT_ON {
                    attempt = 0;
                }
                match result {
                    Ok(()) if seg.end().is_none() || seg.is_done() => return Ok(()),
                    Ok(()) => Failure::Retry(crate::msg!("server_download_closedEarly")),
                    Err(e) => e,
                }
            }
        };
        match err {
            Failure::Retry(msg) | Failure::Busy(msg) if ctx.ranges && attempt < SEGMENT_RETRIES => {
                attempt += 1;
                tracing::debug!(seg = seg.idx, attempt, "segment retry: {msg}");
                // Staggered by segment, so refused segments do not ask again all at once
                let stagger = Duration::from_millis(250 * seg.idx.unsigned_abs());
                cancellable(
                    &ctx.cancel,
                    tokio::time::sleep(Duration::from_secs(2 * attempt as u64) + stagger),
                )
                .await?;
            }
            other => return Err(other),
        }
    }
}

/// Whether it answers with the bytes from `pos`. Those of another place would make a broken file of
/// the right size.
pub fn is_range_from(answer: &Response, pos: u64) -> bool {
    let range = answer.headers().get(CONTENT_RANGE);
    let range = range.and_then(|v| v.to_str().ok()).unwrap_or_default();
    let start = range.trim().strip_prefix("bytes").map(str::trim_start);
    let start = start.and_then(|r| r.split_once('-')?.0.parse().ok());
    answer.status() == StatusCode::PARTIAL_CONTENT && start.is_none_or(|start: u64| start == pos)
}

async fn pump(
    ctx: &Transfer,
    seg: &Seg,
    answer: Answer,
    file: &mut BufWriter<tokio::fs::File>,
) -> Result<(), Failure> {
    let mut stream = answer.stream();
    let mut unflushed = 0u64;
    let mut last_flush = Instant::now();
    loop {
        let next = cancellable(
            &ctx.cancel,
            tokio::time::timeout(READ_TIMEOUT, stream.next()),
        )
        .await?;
        let chunk = match next {
            Err(_) => return Err(Failure::Retry(crate::msg!("server_download_readTimeout"))),
            Ok(None) => return Ok(()),
            Ok(Some(Err(e))) => return Err(net_failure(e, ctx.source.proxy.as_deref())),
            Ok(Some(Ok(c))) => c,
        };
        let data = &chunk[..seg.claim(chunk.len())];
        if data.is_empty() && !chunk.is_empty() {
            return Ok(());
        }
        cancellable(&ctx.cancel, ctx.engine.limiter.consume(data.len())).await?;
        if let Some(d) = &ctx.decrypt {
            let mut plain = data.to_vec();
            d.apply(seg.pos(), &mut plain);
            file.write_all(&plain).await.map_err(|e| ctx.lost(seg, e))?;
        } else {
            file.write_all(data).await.map_err(|e| ctx.lost(seg, e))?;
        }
        let n = data.len() as u64;
        seg.done.fetch_add(n, Ordering::Relaxed);
        ctx.progress.done.fetch_add(n, Ordering::Relaxed);
        unflushed += n;
        if unflushed >= FLUSH_BYTES || last_flush.elapsed() > Duration::from_secs(2) {
            file.flush().await.map_err(|e| ctx.lost(seg, e))?;
            seg.safe
                .store(seg.done.load(Ordering::Relaxed), Ordering::Relaxed);
            unflushed = 0;
            last_flush = Instant::now();
        }
        if seg.is_done() {
            return Ok(());
        }
    }
}

#[cfg(test)]
#[path = "drops_tests.rs"]
mod drops_tests;
