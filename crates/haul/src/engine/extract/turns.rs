//! The turns of the archives: so many at a time, in the order they came. How many can change while
//! some run, which a semaphore cannot take back.

use std::collections::VecDeque;
use std::sync::Mutex;

use tokio::sync::Notify;

pub(super) struct Turns {
    state: Mutex<State>,
    changed: Notify,
}

struct State {
    at_once: u32,
    running: u32,
    /// Those that wait, the first one in front.
    line: VecDeque<u64>,
    last: u64,
}

/// The turn of one archive, until it is dropped.
pub(super) struct Turn<'a>(&'a Turns);

/// A place in the line, left when it is dropped: with its turn, or because it gave up.
struct Place<'a> {
    turns: &'a Turns,
    id: u64,
}

impl Turns {
    pub(super) fn new(at_once: u32) -> Self {
        Self {
            state: Mutex::new(State {
                at_once,
                running: 0,
                line: VecDeque::new(),
                last: 0,
            }),
            changed: Notify::new(),
        }
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let done = change(&mut self.state.lock().unwrap());
        self.changed.notify_waiters();
        done
    }

    /// For those that wait too. The ones that run go on.
    pub(super) fn set_limit(&self, at_once: u32) {
        self.change(|s| s.at_once = at_once);
    }

    pub(super) async fn next(&self) -> Turn<'_> {
        let id = self.change(|s| {
            s.last += 1;
            s.line.push_back(s.last);
            s.last
        });
        let place = Place { turns: self, id };
        loop {
            // Before looking: a change after that wakes it.
            let changed = self.changed.notified();
            if place.has_turn() {
                return Turn(self);
            }
            changed.await;
        }
    }
}

impl Place<'_> {
    fn has_turn(&self) -> bool {
        let mut state = self.turns.state.lock().unwrap();
        let free = state.running < state.at_once && state.line.front() == Some(&self.id);
        state.running += u32::from(free);
        free
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.turns.change(|s| s.line.retain(|id| *id != self.id));
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.change(|s| s.running -= 1);
    }
}
