//! What a running download blocks: one of the parallel slots, and its hoster's turn.
//!
//! A download that waits for a person (captcha, password) can wait for minutes and loads
//! nothing meanwhile, so it gives its slot away. So do the ones behind it, whose plugin call
//! waits for the same session. When the answer comes they go on at once: the hoster's link would
//! expire if it had to wait for a free slot, so for a while more downloads than the setting
//! allows may run. A hoster that serves one link at a time (`serial`) gets one at a time, the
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

    /// Whether the download takes one of the parallel slots.
    pub(super) fn taken(&self) -> bool {
        self.0.waits.load(Ordering::SeqCst) == 0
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
        let state = &self.slot.0;
        if self.hoster {
            state.hoster_waits.fetch_sub(1, Ordering::SeqCst);
        }
        state.waits.fetch_sub(1, Ordering::SeqCst);
        state.wake.notify_one();
    }
}

/// One plugin call of a session at a time.
#[derive(Default)]
pub struct Turns {
    lock: Arc<Mutex<()>>,
    /// The call that has the turn waits for a person.
    asking: watch::Sender<bool>,
}

impl Turns {
    /// Waits for the turn; `slot` is given away while a person holds it up.
    pub async fn take(&self, slot: Option<&Slot>) -> OwnedMutexGuard<()> {
        let turn = self.lock.clone().lock_owned();
        tokio::pin!(turn);
        let mut asking = self.asking.subscribe();
        loop {
            let held_up = *asking.borrow_and_update();
            let _waiting = slot.filter(|_| held_up).map(|s| s.wait(true));
            tokio::select! {
                turn = &mut turn => return turn,
                // Never fails: `self` has the sender.
                _ = asking.changed() => {}
            }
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
            turns.asking.send_replace(true);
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
            turns.asking.send_replace(false);
        }
    }
}
