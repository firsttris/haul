//! Where the desktop keeps its data and puts the downloads (XDG base and user directories).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .context("HOME is not set")
}

/// `$XDG_DATA_HOME/haul`, by default `~/.local/share/haul`. A relative value is invalid by the
/// spec and ignored.
pub fn data_dir(home: &Path, xdg_data_home: Option<String>) -> PathBuf {
    xdg_dir(home, xdg_data_home, ".local/share").join("haul")
}

/// `$XDG_CONFIG_HOME`, by default `~/.config`.
pub fn config_home(home: &Path, xdg_config_home: Option<String>) -> PathBuf {
    xdg_dir(home, xdg_config_home, ".config")
}

fn xdg_dir(home: &Path, value: Option<String>, default: &str) -> PathBuf {
    value
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(default))
}

/// The user's download folder, as `xdg-user-dir DOWNLOAD` names it: `XDG_DOWNLOAD_DIR` from
/// `user-dirs.dirs` in the config folder. Without one, `~/Downloads` (xdg-user-dir would answer
/// the home folder itself).
pub fn download_dir(home: &Path, xdg_config_home: Option<String>) -> PathBuf {
    let file = config_home(home, xdg_config_home).join("user-dirs.dirs");
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| user_dir(&text, "DOWNLOAD", home))
        .unwrap_or_else(|| home.join("Downloads"))
}

/// One entry of `user-dirs.dirs`: `XDG_<NAME>_DIR="$HOME/…"` or an absolute path.
fn user_dir(text: &str, name: &str, home: &Path) -> Option<PathBuf> {
    let key = format!("XDG_{name}_DIR=");
    let value = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.strip_prefix(&key))?;
    let value = value.trim().trim_matches('"');
    if let Some(rest) = value.strip_prefix("$HOME") {
        let rest = rest.trim_start_matches('/');
        return Some(if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        });
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

/// The key for stored account passwords (`APP_SECRET` on a server): made on the first start and
/// kept in the data folder, readable only by the user.
pub fn secret(data: &Path) -> Result<String> {
    let file = data.join("secret");
    if let Ok(s) = std::fs::read_to_string(&file) {
        let s = s.trim();
        if !s.is_empty() {
            return Ok(s.to_string());
        }
    }
    let secret = crate::crypto::random_token();
    write_private(&file, &secret)?;
    Ok(secret)
}

/// Writes a file only the user can read (0600), replacing it whole.
pub fn write_private(file: &Path, content: &str) -> Result<()> {
    let tmp = file.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("writing {}", tmp.display()))?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, file).with_context(|| format!("writing {}", file.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_follows_xdg_data_home() {
        let home = Path::new("/home/ana");
        assert_eq!(
            data_dir(home, None),
            PathBuf::from("/home/ana/.local/share/haul")
        );
        assert_eq!(
            data_dir(home, Some("/data/xdg".into())),
            PathBuf::from("/data/xdg/haul")
        );
        // Relative values are invalid by the XDG spec
        assert_eq!(
            data_dir(home, Some("rel".into())),
            PathBuf::from("/home/ana/.local/share/haul")
        );
    }

    #[test]
    fn download_dir_reads_user_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        let xdg = Some(config.display().to_string());
        // No user-dirs.dirs: ~/Downloads
        assert_eq!(download_dir(&home, xdg.clone()), home.join("Downloads"));
        std::fs::write(
            config.join("user-dirs.dirs"),
            "# written by xdg-user-dirs-update\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\nXDG_DOWNLOAD_DIR=\"$HOME/Herunterladen\"\n",
        )
        .unwrap();
        assert_eq!(download_dir(&home, xdg.clone()), home.join("Herunterladen"));
        std::fs::write(
            config.join("user-dirs.dirs"),
            "XDG_DOWNLOAD_DIR=\"/mnt/data/dl\"\n",
        )
        .unwrap();
        assert_eq!(download_dir(&home, xdg), PathBuf::from("/mnt/data/dl"));
    }

    #[test]
    fn user_dir_set_to_home_means_home() {
        let home = Path::new("/home/ana");
        assert_eq!(
            user_dir("XDG_DOWNLOAD_DIR=\"$HOME/\"", "DOWNLOAD", home),
            Some(home.to_path_buf())
        );
        assert_eq!(
            user_dir("XDG_MUSIC_DIR=\"$HOME/Music\"", "DOWNLOAD", home),
            None
        );
    }

    #[test]
    fn secret_is_made_once_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let first = secret(dir.path()).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(secret(dir.path()).unwrap(), first);
        let mode = std::fs::metadata(dir.path().join("secret"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
