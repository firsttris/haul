use super::slot::Slot;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicU8, AtomicUsize, Ordering};

/// Live counters of a running download, shared between worker and progress ticker.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// -1 while unknown.
    pub size: AtomicI64,
    /// What happens after the last byte: `PHASE_*`.
    pub phase: AtomicU8,
    /// Segments receiving bytes right now.
    pub transferring: AtomicUsize,
    /// What the download blocks for the others.
    pub slot: Slot,
}

impl Progress {
    pub fn loads(&self) -> bool {
        self.transferring.load(Ordering::SeqCst) > 0
    }
}

/// Downloading (or anything without its own label).
pub const PHASE_DOWNLOAD: u8 = 0;
/// All bytes there, waiting for its turn to verify the checksum (`Engine::hash_checks`).
pub const PHASE_HASH_WAIT: u8 = 1;
/// Verifying the checksum.
pub const PHASE_HASHING: u8 = 2;

/// The phase as the UI gets it; none while downloading.
pub fn phase_name(phase: u8) -> Option<&'static str> {
    match phase {
        PHASE_HASH_WAIT => Some("hashWait"),
        PHASE_HASHING => Some("hashing"),
        _ => None,
    }
}
