//! Puts a finished file into its folder: complete or not at all, and never over another file.

use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// How much is copied between two looks whether the copy is still wanted.
const PIECE: u64 = 64 << 20;

/// What to do when the name is taken.
#[derive(Clone, Copy, PartialEq)]
pub enum Taken {
    /// `AlreadyExists`, and the file stays where it was.
    Fail,
    /// `name (1).ext`.
    Rename,
}

/// Held for the moment in which a name is looked up and taken, and in which an empty folder
/// goes; not while a file is copied. So whoever puts files into one folder at the same time
/// never gets the same name, and no folder goes from under a file.
#[derive(Default)]
pub struct Placing(Mutex<()>);

impl Placing {
    /// Moves `from` to `to` and returns where it is now; `id` is the download's.
    pub async fn place(
        &self,
        id: i64,
        from: &Path,
        to: &Path,
        taken: Taken,
    ) -> std::io::Result<PathBuf> {
        let never = CancellationToken::new();
        self.place_unless(&never, id, from, to, taken).await
    }

    /// The same; a copy that is cancelled ends at once with `Interrupted` and leaves nothing.
    pub async fn place_unless(
        &self,
        cancel: &CancellationToken,
        id: i64,
        from: &Path,
        to: &Path,
        taken: Taken,
    ) -> std::io::Result<PathBuf> {
        let dir = to.parent().unwrap_or(Path::new("/"));
        // Another file system (tmp and done on two volumes): copy into the folder under a hidden
        // name and rename it into place, so an interrupted copy never shows up as a cut-off file
        // under the real name. Always the same one for a download: its next try replaces it.
        let partial = partial(dir, id);
        let mut copy = Copy::default();
        let renamed = {
            let _alone = self.0.lock().await;
            tokio::fs::create_dir_all(dir).await?;
            let free = free_name(to, taken).await?;
            let renamed = tokio::fs::rename(from, &free).await.is_ok();
            if !renamed {
                copy.to = Some(partial.clone());
                // From now on the folder is not empty.
                tokio::fs::File::create(&partial).await?;
            }
            renamed.then_some(free)
        };
        if let Some(free) = renamed {
            sync_folder(dir).await;
            return Ok(free);
        }
        let placed = async {
            // Only the copy: what follows is quick and belongs together.
            tokio::select! {
                copied = copy_contents(from, &partial, copy.given_up.clone()) => copied?,
                () = cancel.cancelled() => {
                    copy.given_up.store(true, Ordering::Relaxed);
                    return Err(ErrorKind::Interrupted.into());
                }
            }
            let _alone = self.0.lock().await;
            let free = free_name(to, taken).await?;
            tokio::fs::rename(&partial, &free).await?;
            Ok(free)
        };
        let placed: std::io::Result<PathBuf> = placed.await;
        copy.to = None;
        let Ok(to) = &placed else {
            let _ = tokio::fs::remove_file(&partial).await;
            return placed;
        };
        sync_folder(dir).await;
        match tokio::fs::remove_file(from).await {
            // It stays where it was, so the copy must not: the next try would find the name taken.
            Err(e) if e.kind() != ErrorKind::NotFound => {
                let _ = tokio::fs::remove_file(to).await;
                Err(e)
            }
            _ => placed,
        }
    }

    /// Removes the folder if nothing is in it.
    pub async fn remove_empty(&self, dir: &Path) {
        let _alone = self.0.lock().await;
        let _ = tokio::fs::remove_dir(dir).await;
    }
}

/// Where a file is copied before it gets its name in `dir`.
pub fn partial(dir: &Path, id: i64) -> PathBuf {
    dir.join(format!(".haul-move-{id}"))
}

/// A copy that is running. Dropped with the task that waits for it (`stop_worker`), it stops and
/// its file goes: nobody would come back for it, and the Done view does not show it.
#[derive(Default)]
struct Copy {
    to: Option<PathBuf>,
    given_up: Arc<AtomicBool>,
}

impl Drop for Copy {
    fn drop(&mut self) {
        if let Some(to) = self.to.take() {
            self.given_up.store(true, Ordering::Relaxed);
            tokio::task::spawn_blocking(move || std::fs::remove_file(to));
        }
    }
}

/// Has the new name on the disk before the database says so or the original goes. As far as the
/// file system can: the file is there either way.
async fn sync_folder(dir: &Path) {
    if let Ok(dir) = tokio::fs::File::open(dir).await {
        let _ = dir.sync_all().await;
    }
}

/// Whether something is there, a link to nowhere too.
pub async fn is_taken(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path).await.is_ok()
}

async fn free_name(to: &Path, taken: Taken) -> std::io::Result<PathBuf> {
    if !is_taken(to).await {
        return Ok(to.to_path_buf());
    }
    if taken == Taken::Fail {
        return Err(ErrorKind::AlreadyExists.into());
    }
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (&*name, String::new()),
    };
    for i in 1.. {
        let next = to.with_file_name(format!("{stem} ({i}){ext}"));
        if !is_taken(&next).await {
            return Ok(next);
        }
    }
    unreachable!()
}

/// The result of a sync; a file system that has none is no error.
pub fn if_it_can(synced: std::io::Result<()>) -> std::io::Result<()> {
    match synced {
        Err(e) if matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::Unsupported) => Ok(()),
        synced => synced,
    }
}

/// Copies the bytes only. `fs::copy` also sets the source's mode on the copy, and a ZFS dataset
/// with NFSv4 ACLs (TrueNAS, `aclmode=restricted`) refuses every chmod with EPERM, even to root.
/// The copy gets the mode of any new file in its folder instead.
async fn copy_contents(from: &Path, to: &Path, given_up: Arc<AtomicBool>) -> std::io::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let source = std::fs::File::open(from)?;
        // Made by `place`. If it is gone again, nobody wants it any more.
        let mut target = std::fs::OpenOptions::new().write(true).open(to)?;
        // Piece by piece to look whether it is still wanted. `io::copy` leaves each to the kernel,
        // which shares the blocks where the file system can.
        while std::io::copy(&mut (&source).take(PIECE), &mut target)? > 0 {
            if given_up.load(Ordering::Relaxed) {
                return Err(ErrorKind::Interrupted.into());
            }
        }
        // The original goes next.
        if_it_can(target.sync_all())
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_file_that_cannot_leave_its_folder_leaves_no_copy() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("status");
        // Readable, but not even root can remove it.
        let from = Path::new("/proc/self/status");
        let placed = Placing::default().place(1, from, &to, Taken::Fail).await;
        placed.unwrap_err();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_failure_leaves_nothing_under_the_target_name() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("done/file.bin");
        // The source does not exist: rename and copy fail.
        let from = dir.path().join("missing");
        let placed = Placing::default().place(1, &from, &to, Taken::Rename).await;
        placed.unwrap_err();
        assert_eq!(std::fs::read_dir(to.parent().unwrap()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_taken_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        let placing = Placing::default();
        for (name, next) in [("a.tar", "a (1).tar"), (".hidden", ".hidden (1)")] {
            std::fs::write(path(name), "old").unwrap();
            std::fs::write(path("new"), "new").unwrap();
            let (from, to) = (path("new"), path(name));
            let failed = placing.place(1, &from, &to, Taken::Fail).await;
            assert_eq!(failed.unwrap_err().kind(), ErrorKind::AlreadyExists);
            let placed = placing.place(1, &from, &to, Taken::Rename).await;
            assert_eq!(placed.unwrap(), path(next));
            assert_eq!(std::fs::read_to_string(path(name)).unwrap(), "old");
            assert_eq!(std::fs::read_to_string(path(next)).unwrap(), "new");
        }
    }

    /// `stop_worker` gives up a download that is still copied after 15 seconds.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_given_up_stops_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let shm = tempfile::tempdir_in("/dev/shm").unwrap();
        let (pipe, to) = (shm.path().join("pipe"), dir.path().join("New/a.bin"));
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let (from, target) = (pipe.clone(), to.clone());
        let copy = tokio::spawn(async move {
            let placing = Placing::default();
            placing.place(1, &from, &target, Taken::Rename).await
        });
        let writer = tokio::task::spawn_blocking(move || {
            std::fs::OpenOptions::new().write(true).open(pipe).unwrap()
        });
        let mut writer = writer.await.unwrap();
        copy.abort();
        copy.await.unwrap_err();
        // The pipe breaks once the copy reads no more.
        let stopped = tokio::task::spawn_blocking(move || {
            let block = vec![7; 1 << 20];
            (0..500).any(|_| std::io::Write::write_all(&mut writer, &block).is_err())
        });
        assert!(stopped.await.unwrap(), "it went on to the end");
        let left = || std::fs::read_dir(to.parent().unwrap()).unwrap().count();
        for _ in 0..100 {
            if left() == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(left(), 0);
    }

    /// Another file takes the name while this one is still copied from another disk (a pipe: the
    /// copy lasts until somebody writes to it).
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_name_taken_during_a_copy() {
        for (taken, own) in [(Taken::Fail, None), (Taken::Rename, Some("a (1).bin"))] {
            let dir = tempfile::tempdir().unwrap();
            let shm = tempfile::tempdir_in("/dev/shm").unwrap();
            let (pipe, to) = (shm.path().join("pipe"), dir.path().join("New/a.bin"));
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            let placing = Arc::new(Placing::default());
            let (p, from, target) = (placing.clone(), pipe.clone(), to.clone());
            let copy = tokio::spawn(async move { p.place(1, &from, &target, taken).await });
            // Opens once the copy reads.
            let writer = tokio::task::spawn_blocking(move || {
                std::fs::OpenOptions::new().write(true).open(pipe).unwrap()
            });
            let mut writer = writer.await.unwrap();

            let other = shm.path().join("other");
            std::fs::write(&other, "other").unwrap();
            // The copy is in the folder, so it does not go.
            placing.remove_empty(to.parent().unwrap()).await;
            let placed = placing.place(2, &other, &to, Taken::Fail).await;
            assert_eq!(placed.unwrap(), to);
            std::io::Write::write_all(&mut writer, b"own").unwrap();
            drop(writer);

            let placed = copy.await.unwrap();
            assert_eq!(placed.ok(), own.map(|name| to.with_file_name(name)));
            assert_eq!(std::fs::read_to_string(&to).unwrap(), "other");
            let files = std::fs::read_dir(to.parent().unwrap()).unwrap().count();
            assert_eq!(files, 1 + usize::from(own.is_some()), "no copy left");
        }
    }

    #[tokio::test]
    async fn copy_leaves_the_mode_to_the_target_folder() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode();
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.part"), dir.path().join("a.bin"));
        let fresh = dir.path().join("fresh");
        std::fs::write(&fresh, "").unwrap();
        std::fs::write(&from, "content").unwrap();
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o700)).unwrap();

        // As `place` makes it.
        std::fs::File::create(&to).unwrap();
        copy_contents(&from, &to, Arc::default()).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"content");
        assert_eq!(mode(&to), mode(&fresh));
    }
}
