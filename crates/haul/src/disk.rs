//! Free space of the file system a path is on.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Space {
    pub total: u64,
    pub free: u64,
    /// Tells file systems apart: two paths with the same one share their space.
    pub device: u64,
    /// Tells mounts apart: only within one can a file be renamed instead of copied. Two volumes
    /// of a container are two mounts, also when they are folders of one disk.
    pub mount: u64,
}

/// Never filled up: a disk at zero stops the database too. A hundredth of the disk at most.
const KEEP_FREE: u64 = 100 << 20;

impl Space {
    pub fn usable(&self) -> u64 {
        self.free.saturating_sub(KEEP_FREE.min(self.total / 100))
    }
}

/// The space at `path`, or at the closest folder above that exists. `None` where the file
/// system does not tell. Can hang on a network drive that went away: not for the async runtime.
pub fn space(path: &Path) -> Option<Space> {
    let (path, meta) = path
        .ancestors()
        .find_map(|p| std::fs::metadata(p).ok().map(|m| (p, m)))?;
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` is a properly sized out-parameter.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 || st.f_blocks == 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)] // statvfs field types differ between platforms
    let (frsize, blocks, available) = (st.f_frsize as u64, st.f_blocks as u64, st.f_bavail as u64);
    Some(Space {
        total: blocks * frsize,
        free: available * frsize,
        device: meta.dev(),
        mount: mount_id(&c).unwrap_or(meta.dev()),
    })
}

#[cfg(target_os = "linux")]
fn mount_id(path: &std::ffi::CStr) -> Option<u64> {
    let mut st: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is NUL-terminated and `st` is a properly sized out-parameter.
    let ok = unsafe {
        libc::statx(
            libc::AT_FDCWD,
            path.as_ptr(),
            0,
            libc::STATX_MNT_ID,
            &mut st,
        ) == 0
    };
    // Kernels before 5.8 do not fill it in.
    (ok && st.stx_mask & libc::STATX_MNT_ID != 0).then_some(st.stx_mnt_id)
}

#[cfg(not(target_os = "linux"))]
fn mount_id(_: &std::ffi::CStr) -> Option<u64> {
    None
}

/// Whether a file copied from one folder to the other shares its blocks with the original (btrfs,
/// XFS), so that the copy needs no room. Tried out with a small file: XFS can do without.
#[cfg(target_os = "linux")]
pub fn clones(from: &Path, to: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let name = format!(".haul-clone-{}", rand::random::<u32>());
    let (from, to) = (from.join(&name), to.join(&name));
    let cloned = (|| {
        std::fs::write(&from, [7; 4096])?;
        let (source, copy) = (std::fs::File::open(&from)?, std::fs::File::create(&to)?);
        // SAFETY: both descriptors are open for the length of the call.
        Ok::<_, std::io::Error>(unsafe {
            libc::ioctl(copy.as_raw_fd(), libc::FICLONE, source.as_raw_fd()) == 0
        })
    })();
    let _ = std::fs::remove_file(&from);
    let _ = std::fs::remove_file(&to);
    cloned.unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
pub fn clones(_: &Path, _: &Path) -> bool {
    false
}

/// What a file takes on its disk, 0 if there is none: a file being loaded has holes.
pub fn occupied(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.blocks() * 512)
}

/// `7.2 GB`, in the units of the UI (1 KB = 1024 bytes).
pub fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let step = (0..units.len() - 1)
        .find(|i| bytes < 1 << (10 * (i + 1)))
        .unwrap_or(units.len() - 1);
    let value = bytes as f64 / (1u64 << (10 * step)) as f64;
    let digits = usize::from(step > 0 && value < 100.0);
    format!("{value:.digits$} {}", units[step])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_missing_counts_as_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let here = space(dir.path()).unwrap();
        assert!(here.total > 0 && here.free <= here.total);
        let missing = space(&dir.path().join("not/yet/there")).unwrap();
        assert_eq!((missing.device, missing.mount), (here.device, here.mount));
    }

    #[test]
    fn readable_sizes() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(7_730_941_133), "7.2 GB");
        assert_eq!(human(250 << 20), "250 MB");
        assert_eq!(human(3 << 40), "3.0 TB");
    }

    /// `HAUL_TEST_CLONES`: a folder on btrfs or XFS.
    #[test]
    fn trying_out_a_clone_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        clones(dir.path(), dir.path());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(!clones(dir.path(), &dir.path().join("missing")));
        if let Some(dir) = std::env::var_os("HAUL_TEST_CLONES") {
            assert!(clones(dir.as_ref(), dir.as_ref()));
        }
    }
}
