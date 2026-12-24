//! The transfer of one download over several connections: each loads its own range of the file,
//! and one that is done takes over half of what the slowest still has to do.

use std::io::SeekFrom;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use reqwest::{Response, StatusCode};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::segments::{self, Seg};
use super::worker::{cancellable, http_failure, net_failure, Failure, Source};
use super::{Engine, Progress};

const READ_TIMEOUT: Duration = Duration::from_secs(60);
const FLUSH_BYTES: u64 = 8 * 1024 * 1024;
const SEGMENT_RETRIES: u32 = 3;
/// How long a connection that takes over waits for the server's answer.
const TAKE_OVER_TIMEOUT: Duration = Duration::from_secs(20);

/// What the connections of a download share.
pub struct Transfer {
    pub id: i64,
    pub engine: Arc<Engine>,
    pub source: Arc<Source>,
    pub path: PathBuf,
    pub segs: Mutex<Vec<Arc<Seg>>>,
    /// One connection takes over at a time, so two do not ask for the same bytes.
    pub taking: tokio::sync::Mutex<()>,
    /// Nothing is taken over any more: the server has refused a connection.
    pub fixed: AtomicBool,
    pub progress: Arc<Progress>,
    pub cancel: CancellationToken,
    pub ranges: bool,
    /// Encrypted by the hoster (mega.nz): decrypted at each byte's position in the file.
    pub decrypt: Option<Arc<super::crypt::Decrypt>>,
}

impl Transfer {
    fn segs(&self) -> Vec<Arc<Seg>> {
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
        for seg in self.segs().into_iter().filter(|s| !s.is_done()) {
            let (transfer, first) = (self.clone(), first.take());
            set.spawn(async move { transfer.connection(seg, first).await });
        }
        let mut failure: Option<Failure> = None;
        let mut persist = tokio::time::interval(Duration::from_secs(3));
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
                    let _ = self.persist().await;
                }
            }
        }
        self.persist().await?;
        Ok(failure)
    }

    /// One connection: its own segment, then what it can take over from others.
    async fn connection(
        self: Arc<Self>,
        mut seg: Arc<Seg>,
        mut first: Option<Response>,
    ) -> Result<(), Failure> {
        loop {
            run_segment(&self, &seg, first.take()).await?;
            let Some((next, answer)) = self.take_over().await? else {
                return Ok(());
            };
            (seg, first) = (next, Some(answer));
        }
    }

    /// The second half of the segment with the most left. It is taken only once the server has
    /// answered for it: a refusal must not harm a download that runs.
    async fn take_over(&self) -> Result<Option<(Arc<Seg>, Response)>, Failure> {
        let _alone = cancellable(&self.cancel, self.taking.lock()).await?;
        while !self.fixed.load(Ordering::Relaxed) {
            let rests = self.segs().into_iter().filter_map(|s| Some((s.rest()?, s)));
            let Some((rest, from)) = rests.max_by_key(|(rest, _)| rest.end - rest.start) else {
                return Ok(None);
            };
            let mid = rest.start + (rest.end - rest.start) / 2;
            let ask = self.source.get(mid, Some(rest.end)).send();
            let answer = tokio::time::timeout(TAKE_OVER_TIMEOUT, ask);
            let answer = match cancellable(&self.cancel, answer).await? {
                Ok(Ok(answer)) if answer.status() == StatusCode::PARTIAL_CONTENT => answer,
                _ => {
                    tracing::debug!(self.id, "no other connection for the rest");
                    self.fixed.store(true, Ordering::Relaxed);
                    break;
                }
            };
            if !from.give_away(mid) {
                continue;
            }
            let idx = self.segs.lock().unwrap().len() as i64;
            let seg = Arc::new(Seg::new(idx, mid, Some(rest.end), 0));
            self.segs.lock().unwrap().push(seg.clone());
            let mut tx = self.engine.db.begin().await?;
            sqlx::query("UPDATE segments SET \"end\" = ? WHERE download_id = ? AND idx = ?")
                .bind(mid as i64)
                .bind(self.id)
                .bind(from.idx)
                .execute(&mut *tx)
                .await?;
            segments::insert(&mut tx, self.id, &seg, Some(rest.end)).await?;
            tx.commit().await?;
            tracing::debug!(self.id, from = from.idx, seg = idx, "takes over the rest");
            return Ok(Some((seg, answer)));
        }
        Ok(None)
    }

    async fn persist(&self) -> Result<(), Failure> {
        let mut tx = self.engine.db.begin().await?;
        let mut sum = 0u64;
        for s in self.segs() {
            let safe = s.safe.load(Ordering::Relaxed);
            sum += safe;
            sqlx::query("UPDATE segments SET done = ? WHERE download_id = ? AND idx = ?")
                .bind(safe as i64)
                .bind(self.id)
                .bind(s.idx)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("UPDATE downloads SET bytes_done = ? WHERE id = ?")
            .bind(sum as i64)
            .bind(self.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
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

async fn run_segment(
    ctx: &Transfer,
    seg: &Seg,
    mut first: Option<Response>,
) -> Result<(), Failure> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .open(&ctx.path)
        .await?;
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
                    Ok(r) if r.status() == StatusCode::PARTIAL_CONTENT => Ok(r),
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

async fn pump(
    ctx: &Transfer,
    seg: &Seg,
    resp: Response,
    file: &mut tokio::fs::File,
) -> Result<(), Failure> {
    let mut stream = resp.bytes_stream();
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
mod tests {
    use super::*;

    /// The write that fails is told by the next one or by the flush: its bytes are not there.
    #[tokio::test]
    async fn bytes_a_full_disk_refused_are_not_counted() {
        use axum::routing::get;
        let dir = tempfile::tempdir().unwrap();
        let plugins = crate::plugins::PluginManager::new(vec![], None);
        let engine = super::super::engine_tests::engine_with(dir.path(), plugins).await;
        let app = axum::Router::new().route("/f", get(|| async { vec![7u8; 1_000_000] }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/f", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let progress = Arc::new(Progress::default());
        let seg = Arc::new(Seg::new(0, 0, Some(1_000_000), 0));
        let first = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(&url)
            .send()
            .await
            .unwrap();
        let ctx = Transfer {
            id: 1,
            engine,
            source: Arc::new(Source {
                client: reqwest::Client::new(),
                proxy: None,
                url,
                headers: Default::default(),
                no_ranges: false,
            }),
            path: "/dev/full".into(),
            segs: Mutex::new(vec![seg.clone()]),
            taking: Default::default(),
            fixed: AtomicBool::new(true),
            progress: progress.clone(),
            cancel: CancellationToken::new(),
            ranges: true,
            decrypt: None,
        };
        let failure = run_segment(&ctx, &seg, Some(first)).await.unwrap_err();
        assert!(matches!(failure, Failure::Wait(..)), "{failure:?}");
        assert_eq!(seg.safe.load(Ordering::Relaxed), 0);
        assert_eq!(seg.done.load(Ordering::Relaxed), 0);
        assert_eq!(progress.done.load(Ordering::Relaxed), 0);
    }
}
