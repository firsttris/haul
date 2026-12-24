//! Room on the disks for a download, looked for once the server told its real size: the sizes in
//! the list can be estimates. A download that does not fit waits and looks again, without
//! resolving its link (that may cost a captcha or traffic) and without using up an attempt; a
//! smaller one behind it may still fit. Videos are not looked at: nobody knows their size before
//! yt-dlp is done.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use super::worker::Failure;
use super::{Engine, Progress};
use crate::db::{status, Download};
use crate::disk::{human, occupied, Space};
use crate::events::Topic;
use crate::util::now_ms;

/// How long a download waits before it looks for room again.
const LOOK_AGAIN_SECS: u64 = 60;
/// How long it waits after a write failed because the disk was full, although there was room:
/// the next try resolves the link again.
pub(super) const DISK_FULL_SECS: u64 = 10 * 60;
/// Never filled up: a disk at zero stops the database too. A hundredth of the disk at most.
const KEEP_FREE: u64 = 100 << 20;
/// A network drive that went away hangs; a download does not wait for the answer.
const DISK_TIMEOUT: Duration = Duration::from_secs(5);
const NO_ROOM: &str = "server_download_noRoom";

impl Engine {
    /// Whether a download that did not fit the last time still does not. It keeps waiting then.
    pub(super) async fn still_no_room(
        self: &Arc<Self>,
        d: &Download,
        progress: &Arc<Progress>,
    ) -> anyhow::Result<bool> {
        let told = d.error.as_deref().is_some_and(|e| e.contains(NO_ROOM));
        let Some(size) = d.size.filter(|_| told) else {
            return Ok(false);
        };
        let Err(Failure::Wait(message, secs)) = self.room_for(d.id, progress, size as u64).await
        else {
            return Ok(false);
        };
        sqlx::query("UPDATE downloads SET error = ?, retry_at = ? WHERE id = ? AND status = ?")
            .bind(message)
            .bind(now_ms() + secs as i64 * 1000)
            .bind(d.id)
            .bind(status::QUEUED)
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        Ok(true)
    }

    /// Looks whether a download of `size` bytes fits and books the room: `progress` counts for
    /// the downloads that look later.
    pub(super) async fn room_for(
        self: &Arc<Self>,
        id: i64,
        progress: &Arc<Progress>,
        size: u64,
    ) -> Result<(), Failure> {
        let this = self.clone();
        let look = tokio::task::spawn_blocking(move || {
            let part = occupied(&this.tmp_path(id));
            let (tmp, done) = (this.space(&this.cfg.tmp_dir), this.space(&this.done_dir()));
            let two_mounts = tmp
                .zip(done)
                .is_some_and(|(t, d)| t.device == d.device && t.mount != d.mount);
            (tmp, done, part, two_mounts && !this.clones())
        });
        let Ok(Ok((tmp, done, part, copies))) = tokio::time::timeout(DISK_TIMEOUT, look).await
        else {
            return Ok(());
        };

        let active = self.active.lock().unwrap();
        // What the running downloads still write, this one not counted, and what they are.
        let (mut to_load, mut whole) = (0, 0);
        for a in active.values() {
            if !Arc::ptr_eq(&a.progress, progress) {
                to_load += a.progress.rest();
                whole += a.progress.size();
            }
        }
        let rest = size.saturating_sub(part);
        match (tmp, done) {
            // Moving the finished file is a copy, for a moment it takes its room twice.
            (Some(t), Some(_)) if copies => {
                fits(t, rest + size, to_load + whole, &self.done_dir())?;
            }
            (Some(t), Some(d)) if t.device != d.device => {
                fits(t, rest, to_load, &self.cfg.tmp_dir)?;
                fits(d, size, whole, &self.done_dir())?;
            }
            (Some(t), _) => fits(t, rest, to_load, &self.cfg.tmp_dir)?,
            (None, _) => {}
        }
        progress.size.store(size as i64, Ordering::Relaxed);
        Ok(())
    }

    /// Whether a finished file gets from tmp to done without taking its room twice.
    #[cfg(not(test))]
    fn clones(&self) -> bool {
        crate::disk::clones(&self.cfg.tmp_dir, &self.done_dir())
    }

    #[cfg(test)]
    fn clones(&self) -> bool {
        self.faked_clones.load(Ordering::Relaxed)
    }

    #[cfg(not(test))]
    fn space(&self, path: &Path) -> Option<Space> {
        crate::disk::space(path)
    }

    #[cfg(test)]
    fn space(&self, path: &Path) -> Option<Space> {
        let faked = self.faked_space.lock().unwrap();
        let space = faked.iter().find(|(p, _)| p == path).map(|(_, s)| *s);
        space.or_else(|| crate::disk::space(path))
    }
}

fn fits(space: Space, needed: u64, booked: u64, path: &Path) -> Result<(), Failure> {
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
        LOOK_AGAIN_SECS,
    ))
}

impl Progress {
    /// 0 while the size is unknown.
    fn size(&self) -> u64 {
        self.size.load(Ordering::Relaxed).max(0) as u64
    }

    /// Bytes still to come.
    fn rest(&self) -> u64 {
        self.size()
            .saturating_sub(self.done.load(Ordering::Relaxed))
    }
}
