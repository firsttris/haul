use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use governor::{DefaultDirectRateLimiter, Quota, RateLimiter};

/// Global bandwidth limit shared by all segments. One cell = 1 KiB.
pub struct Limiter {
    inner: RwLock<Option<(Arc<DefaultDirectRateLimiter>, u32)>>,
    /// All bytes so far: whoever completes a KiB waits for it, so none is counted twice.
    bytes: AtomicU64,
}

impl Limiter {
    pub fn new(kib_per_sec: u32) -> Self {
        let l = Self {
            inner: RwLock::new(None),
            bytes: AtomicU64::new(0),
        };
        l.set_limit(kib_per_sec);
        l
    }

    pub fn set_limit(&self, kib_per_sec: u32) {
        let new = NonZeroU32::new(kib_per_sec)
            .map(|n| (Arc::new(RateLimiter::direct(Quota::per_second(n))), n.get()));
        *self.inner.write().unwrap() = new;
    }

    /// Waits until `bytes` may pass. Returns immediately without a limit.
    pub async fn consume(&self, bytes: usize) {
        let current = self.inner.read().unwrap().clone();
        let Some((limiter, burst)) = current else {
            return;
        };
        let before = self.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
        let mut cells = ((before + bytes as u64) / 1024 - before / 1024) as u32;
        while cells > 0 {
            let n = cells.min(burst);
            // `n <= burst`, so this cannot fail with InsufficientCapacity.
            let _ = limiter.until_n_ready(NonZeroU32::new(n).unwrap()).await;
            cells -= n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn limits() {
        let l = Limiter::new(0);
        let t = Instant::now();
        l.consume(10 << 20).await;
        assert!(t.elapsed().as_millis() < 50);

        l.set_limit(100);
        let t = Instant::now();
        // First 100 KiB is the burst, the next 50 KiB need ~0.5 s.
        l.consume(100 * 1024).await;
        l.consume(50 * 1024).await;
        let ms = t.elapsed().as_millis();
        assert!((400..900).contains(&ms), "{ms}");
    }
    /// Servers send pieces of any size: the length of a TCP segment, or a bit over 4 KiB.
    #[tokio::test]
    async fn odd_pieces_get_the_whole_limit() {
        // Next to pieces of whole KiB, so a busy machine slows down both.
        let load = async |piece: usize| {
            let l = Limiter::new(1000);
            l.consume(1000 * 1024).await;
            let t = Instant::now();
            for _ in 0..500 * 1024 / piece {
                l.consume(piece).await;
            }
            t.elapsed().as_secs_f64()
        };
        for piece in [100, 1448, 4100] {
            let (odd, whole) = tokio::join!(load(piece), load(1024));
            let ratio = odd / whole;
            assert!((0.9..1.2).contains(&ratio), "{piece}: {odd} s, {whole} s");
        }
    }
}
