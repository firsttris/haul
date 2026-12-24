//! Room on the disks for a download, asked before its link is resolved (that may cost a captcha
//! or traffic) and again once its real size is known. A download that does not fit waits and
//! asks again, without using up an attempt; a smaller one behind it may still fit.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::worker::Failure;
use super::{Engine, Progress};
use crate::disk::{human, Space};

/// How long a download waits before it looks for room again.
pub(super) const ASK_AGAIN_SECS: u64 = 60;
/// Never filled up: a disk at zero stops the database too. A hundredth of the disk at most.
const KEEP_FREE: u64 = 100 << 20;

impl Engine {
    /// Checks the room for the rest of a download of `size` bytes, `done` of them loaded, and
    /// books it: `progress` counts for the downloads that ask later.
    pub(super) async fn room_for(
        self: &Arc<Self>,
        progress: &Arc<Progress>,
        size: u64,
        done: u64,
    ) -> Result<(), Failure> {
        let (tmp, finished) = (self.cfg.tmp_dir.clone(), self.done_dir());
        let this = self.clone();
        let (tmp_space, done_space) =
            tokio::task::spawn_blocking(move || (this.space(&tmp), this.space(&finished)))
                .await
                .map_err(anyhow::Error::from)?;

        let active = self.active.lock().unwrap();
        // What the running downloads will still write, this one not counted.
        let booked: u64 = active
            .values()
            .filter(|a| !Arc::ptr_eq(&a.progress, progress))
            .map(|a| a.progress.rest())
            .sum();
        if let Some(s) = tmp_space {
            fits(
                s,
                size.saturating_sub(done),
                booked,
                self.cfg.tmp_dir.clone(),
            )?;
        }
        // On another disk the finished file is a copy.
        if let Some(s) = done_space.filter(|s| tmp_space.is_none_or(|t| t.device != s.device)) {
            fits(s, size, 0, self.done_dir())?;
        }
        progress.done.store(done, Ordering::Relaxed);
        progress.size.store(size as i64, Ordering::Relaxed);
        Ok(())
    }

    #[cfg(not(test))]
    fn space(&self, path: &std::path::Path) -> Option<Space> {
        crate::disk::space(path)
    }

    #[cfg(test)]
    fn space(&self, path: &std::path::Path) -> Option<Space> {
        let faked = self.free_space.lock().unwrap();
        let free = faked.iter().find(|(p, _)| p == path).map(|(_, free)| *free);
        crate::disk::space(path).map(|s| match free {
            // Each faked folder is a disk of its own.
            Some(free) => Space {
                free,
                total: 10_000,
                device: u64::MAX - path.as_os_str().len() as u64,
            },
            None => s,
        })
    }
}

fn fits(space: Space, needed: u64, booked: u64, path: PathBuf) -> Result<(), Failure> {
    let usable = space
        .free
        .saturating_sub(KEEP_FREE.min(space.total / 100))
        .saturating_sub(booked);
    if needed == 0 || needed <= usable {
        return Ok(());
    }
    Err(Failure::Wait(
        crate::msg!(
            "server_download_noRoom",
            path = path.display(),
            needed = human(needed),
            free = human(usable)
        ),
        ASK_AGAIN_SECS,
    ))
}

impl Progress {
    /// Bytes still to come, 0 while the size is unknown.
    fn rest(&self) -> u64 {
        let size = self.size.load(Ordering::Relaxed).max(0) as u64;
        size.saturating_sub(self.done.load(Ordering::Relaxed))
    }
}
