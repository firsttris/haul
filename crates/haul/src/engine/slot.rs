//! What a running download blocks: one of the parallel slots, and its hoster's turn.
//!
//! A download that waits for a person (captcha, password) can wait for minutes and loads
//! nothing meanwhile, so it gives its slot away. When the answer comes it goes on at once: the
//! hoster's link would expire if it had to wait for a free slot, so for a while one download more
//! than the setting allows may run. The ones behind it, whose plugin call waits for the same
//! session, give their slots away too, but have nothing yet that could expire: they go on when the
//! scheduler has a slot for them. A hoster that serves one link at a time (`serial`) gets one at a time, the
//! next ones would only wait for their turn in a slot.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::sync::{watch, Mutex, Notify, OwnedMutexGuard};

#[derive(Clone, Default)]
pub struct Slot(Arc<State>);

#[derive(Default)]
struct State {
    /// Waits for a person, its own or one ahead of it.
    waits: AtomicUsize,
    /// Those of them that the hoster's next downloads would run into as well.
    hoster_waits: AtomicUsize,
    /// The download is having the turn of its `serial` hoster.
    turn: AtomicBool,
    /// Wants its slot back from the scheduler ([`Slot::stand_aside`]).
    wants: AtomicBool,
    granted: Notify,
    /// Wakes the scheduler.
    wake: Arc<Notify>,
}

impl Slot {
    pub(super) fn new(wake: Arc<Notify>, turn: bool) -> Self {
        Self(Arc::new(State {
            turn: AtomicBool::new(turn),
            wake,
            ..Default::default()
        }))
    }

    /// Gives the slot away until the returned guard is dropped. `hoster`: its other downloads
    /// would have to wait too.
    fn wait(&self, hoster: bool) -> Waiting {
        self.0.waits.fetch_add(1, Ordering::SeqCst);
        if hoster {
            self.0.hoster_waits.fetch_add(1, Ordering::SeqCst);
        }
        self.0.wake.notify_one();
        Waiting {
            slot: self.clone(),
            hoster,
        }
    }

    /// Waits without the slot until `over`, then until the scheduler has one for it again.
    /// Dropped half-way, the download is gone, and its slot with it.
    async fn stand_aside(&self, over: impl std::future::Future<Output = ()>) {
        let waiting = self.wait(true);
        over.await;
        // From here on `grant` ends the wait.
        std::mem::forget(waiting);
        self.0.wants.store(true, Ordering::SeqCst);
        self.0.wake.notify_one();
        self.0.granted.notified().await;
    }

    /// Whether the download takes one of the parallel slots.
    pub(super) fn taken(&self) -> bool {
        self.0.waits.load(Ordering::SeqCst) == 0
    }

    /// Gives the slot back to a download that wants it; returns whether it did.
    pub(super) fn grant(&self) -> bool {
        let wanted = self.0.wants.swap(false, Ordering::SeqCst);
        if wanted {
            self.end_wait(true);
            self.0.granted.notify_one();
        }
        wanted
    }

    fn end_wait(&self, hoster: bool) {
        if hoster {
            self.0.hoster_waits.fetch_sub(1, Ordering::SeqCst);
        }
        self.0.waits.fetch_sub(1, Ordering::SeqCst);
        self.0.wake.notify_one();
    }

    pub(super) fn set_turn(&self, turn: bool) {
        if self.0.turn.swap(turn, Ordering::SeqCst) && !turn {
            self.0.wake.notify_one();
        }
    }

    /// Whether the other downloads of its hoster have to wait.
    pub(super) fn holds_hoster(&self) -> bool {
        self.0.turn.load(Ordering::SeqCst) || self.0.hoster_waits.load(Ordering::SeqCst) > 0
    }
}

pub struct Waiting {
    slot: Slot,
    hoster: bool,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.slot.end_wait(self.hoster);
    }
}

/// One plugin call of a session at a time.
#[derive(Default)]
pub struct Turns {
    lock: Arc<Mutex<()>>,
    /// Questions to a person that the call having the turn waits for.
    asking: watch::Sender<usize>,
}

impl Turns {
    /// Waits for the turn; `slot` is given away while a person holds it up.
    pub async fn take(&self, slot: Option<&Slot>) -> OwnedMutexGuard<()> {
        let mut asking = self.asking.subscribe();
        let Some(slot) = slot else {
            return self.lock.clone().lock_owned().await;
        };
        // `wait_for` never fails: `self` has the sender.
        loop {
            tokio::select! {
                biased;
                turn = self.lock.clone().lock_owned() => return turn,
                _ = asking.wait_for(|n| *n > 0) => {}
            }
            let mut over = self.asking.subscribe();
            slot.stand_aside(async move {
                let _ = over.wait_for(|n| *n == 0).await;
            })
            .await;
        }
    }
}

/// What a plugin call holds while it asks a person.
#[derive(Clone, Default)]
pub struct Holds {
    pub slot: Option<Slot>,
    pub turns: Option<Arc<Turns>>,
}

impl Holds {
    /// A person is being asked, until the returned guard is dropped. A captcha comes with every
    /// link of the hoster: its next ones wait, or the questions pile up. A password is for one.
    pub fn asking(&self, captcha: bool) -> Asking {
        if let Some(turns) = &self.turns {
            turns.asking.send_modify(|n| *n += 1);
        }
        Asking {
            turns: self.turns.clone(),
            _waiting: self.slot.as_ref().map(|s| s.wait(captcha)),
        }
    }
}

pub struct Asking {
    turns: Option<Arc<Turns>>,
    _waiting: Option<Waiting>,
}

impl Drop for Asking {
    fn drop(&mut self) {
        if let Some(turns) = &self.turns {
            turns.asking.send_modify(|n| *n -= 1);
        }
    }
}
