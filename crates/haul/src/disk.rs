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
    })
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
        assert_eq!(missing.device, here.device);
    }

    #[test]
    fn readable_sizes() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(7_730_941_133), "7.2 GB");
        assert_eq!(human(250 << 20), "250 MB");
        assert_eq!(human(3 << 40), "3.0 TB");
    }
}
