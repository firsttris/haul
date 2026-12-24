//! What a running download blocks: one of the parallel slots, and its hoster's turn.
//!
//! A download that waits for a person (captcha, password) can wait for minutes and loads
//! nothing meanwhile, so it gives its slot away. When the answer comes it goes on at once: the
//! hoster's link would expire if it had to wait for a free slot, so for a while more downloads
//! than the setting allows may run. A hoster that serves one link at a time (`serial`) gets one
//! at a time, the next ones would only wait for their turn in a slot.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::sync::Notify;

#[derive(Clone, Default)]
pub struct Slot(Arc<State>);

#[derive(Default)]
struct State {
    /// Questions the download is waiting for a person to answer.
    questions: AtomicUsize,
    /// The download is having the turn of its `serial` hoster.
    turn: AtomicBool,
    /// Wakes the scheduler.
    wake: Arc<Notify>,
}

impl Slot {
    pub(super) fn new(wake: Arc<Notify>, turn: bool) -> Self {
        Self(Arc::new(State {
            questions: AtomicUsize::new(0),
            turn: AtomicBool::new(turn),
            wake,
        }))
    }

    /// A person is being asked, until the returned guard is dropped.
    pub fn asking(&self) -> Asking {
        self.0.questions.fetch_add(1, Ordering::SeqCst);
        self.0.wake.notify_one();
        Asking(self.clone())
    }

    /// Whether the download takes one of the parallel slots.
    pub(super) fn taken(&self) -> bool {
        self.0.questions.load(Ordering::SeqCst) == 0
    }

    pub(super) fn set_turn(&self, turn: bool) {
        if self.0.turn.swap(turn, Ordering::SeqCst) && !turn {
            self.0.wake.notify_one();
        }
    }

    /// Whether the other downloads of its hoster have to wait: it has the turn, or its question
    /// is open (one unanswered captcha after the other would pile up).
    pub(super) fn holds_hoster(&self) -> bool {
        self.0.turn.load(Ordering::SeqCst) || !self.taken()
    }
}

pub struct Asking(Slot);

impl Drop for Asking {
    fn drop(&mut self) {
        self.0 .0.questions.fetch_sub(1, Ordering::SeqCst);
        self.0 .0.wake.notify_one();
    }
}
