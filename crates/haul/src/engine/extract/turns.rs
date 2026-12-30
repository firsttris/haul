//! The turns of the archives: so many at a time, in the order they came. How many can change while
//! some run.

use std::sync::Mutex;

use tokio::sync::{Semaphore, SemaphorePermit};

pub(super) struct Turns {
    free: Semaphore,
    limit: Mutex<Limit>,
}

struct Limit {
    at_once: usize,
    /// Turns that run although the limit went below them: they are not free again afterwards.
    too_many: usize,
}

/// The turn of one archive, until it is dropped.
pub(super) struct Turn<'a> {
    turns: &'a Turns,
    /// Only none while it is dropped.
    permit: Option<SemaphorePermit<'a>>,
}

impl Turns {
    pub(super) fn new(at_once: u32) -> Self {
        let at_once = at_once as usize;
        Self {
            free: Semaphore::new(at_once),
            limit: Mutex::new(Limit {
                at_once,
                too_many: 0,
            }),
        }
    }

    /// For those that wait too. The ones that run go on.
    pub(super) fn set_limit(&self, at_once: u32) {
        let mut limit = self.limit.lock().unwrap();
        let before = std::mem::replace(&mut limit.at_once, at_once as usize);
        let fewer = before.saturating_sub(limit.at_once);
        limit.too_many += fewer - self.free.forget_permits(fewer);
        let more = limit.at_once.saturating_sub(before);
        let kept = more.min(limit.too_many);
        limit.too_many -= kept;
        self.free.add_permits(more - kept);
    }

    pub(super) async fn next(&self) -> Turn<'_> {
        loop {
            let permit = self.free.acquire().await.expect("never closed");
            let mut limit = self.limit.lock().unwrap();
            if limit.too_many == 0 {
                return Turn {
                    turns: self,
                    permit: Some(permit),
                };
            }
            // It was on its way to someone when the limit went down.
            limit.too_many -= 1;
            permit.forget();
        }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut limit = self.turns.limit.lock().unwrap();
        let permit = self.permit.take();
        if limit.too_many > 0 {
            limit.too_many -= 1;
            permit.into_iter().for_each(SemaphorePermit::forget);
        }
    }
}
