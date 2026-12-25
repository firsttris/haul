//! The download folder of the desktop (a setting): where finished downloads go. By default the
//! user's download folder with `Haul` in it; `HAUL_DONE_DIR` fixes it, and then the setting is
//! locked. The choice is kept in `desktop.json` in the data folder, read before anything starts,
//! so Haul never creates the default folder for nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::api::{ApiError, ApiResult, App};

const FILE: &str = "desktop.json";

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stored {
    download_folder: Option<PathBuf>,
}

fn read(data: &Path) -> Stored {
    std::fs::read_to_string(data.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write(data: &Path, stored: &Stored) -> anyhow::Result<()> {
    super::paths::write_private(&data.join(FILE), &serde_json::to_string_pretty(stored)?)
}

/// The folder chosen in the settings, if any (and still absolute).
pub fn stored(data: &Path) -> Option<PathBuf> {
    read(data).download_folder.filter(|p| p.is_absolute())
}

/// The download folder when nothing was chosen: `<download folder>/Haul`.
pub fn default_dir() -> anyhow::Result<PathBuf> {
    let home = super::paths::home()?;
    Ok(super::paths::download_dir(&home, super::env("XDG_CONFIG_HOME")).join("Haul"))
}

fn fixed_by_env() -> bool {
    super::env("HAUL_DONE_DIR").is_some()
}

/// The setting as the UI shows it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    path: String,
    default_path: String,
    /// `HAUL_DONE_DIR` names the folder: the setting cannot change it.
    fixed: bool,
}

/// The setting; `None` outside the desktop mode.
pub fn view(app: &App) -> Option<FolderView> {
    app.engine.cfg.desktop_token.as_ref()?;
    Some(FolderView {
        path: app.engine.done_dir().display().to_string(),
        default_path: default_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        fixed: fixed_by_env(),
    })
}

/// Whether `dir` can take the downloads: an absolute path, not the root, the home folder or
/// one of Haul's own folders (the Done view may delete and move everything inside it).
pub fn check(dir: &Path, home: &Path, own: &[&Path]) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err(crate::msg!("server_desktop_folderRelative"));
    }
    let dirs = names(dir);
    let homes = names(home);
    if dirs
        .iter()
        .any(|d| d.parent().is_none() || homes.contains(d))
    {
        return Err(crate::msg!("server_desktop_folderTooWide"));
    }
    let own: Vec<PathBuf> = own.iter().flat_map(|o| names(o)).collect();
    let inside = |d: &PathBuf| own.iter().any(|o| d.starts_with(o) || o.starts_with(d));
    if dirs.iter().any(inside) {
        return Err(crate::msg!("server_desktop_folderOwn"));
    }
    Ok(())
}

/// Both names of `path`: as written and as the file system resolves it. The resolved name
/// catches a folder reached through a link; the written one keeps a link that is itself one of
/// Haul's own folders inside the folder that holds it.
fn names(path: &Path) -> [PathBuf; 2] {
    [lexical(path), resolved(path)]
}

/// `path` as the file system names it, so that one folder under two names compares equal: on
/// Fedora Atomic `/home` links to `/var/home`, and a lexical comparison let the home folder or
/// Haul's own folders through under their other name. The folder may not exist yet, so the
/// deepest existing ancestor is resolved and the rest appended.
fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|base| {
            let real = std::fs::canonicalize(base).ok()?;
            Some(real.join(path.strip_prefix(base).ok()?))
        })
        .map_or_else(|| lexical(path), |p| lexical(&p))
}

/// `dir` with `.` and `..` resolved by name (`/a/b/..` is `/a`), as the file system will.
fn lexical(dir: &Path) -> PathBuf {
    use std::path::Component;
    dir.components().fold(PathBuf::new(), |mut out, c| {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
        out
    })
}

/// Creates the folder and proves that Haul can write to it.
fn prepare(dir: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| crate::msg!("server_desktop_folderUnusable", reason = e);
    std::fs::create_dir_all(dir).map_err(fail)?;
    let probe = dir.join(".haul-write-test");
    std::fs::write(&probe, b"").map_err(fail)?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

#[derive(Deserialize)]
pub struct Change {
    /// The new folder; none goes back to the default.
    path: Option<String>,
}

/// `PUT /api/desktop/download-folder`: moves the download folder for everything that finishes
/// from now on (desktop mode only, and only for a person). Files already downloaded stay where they are.
pub async fn put(
    State(app): State<Arc<App>>,
    _: crate::auth::Person,
    Json(body): Json<Change>,
) -> ApiResult<Json<Option<FolderView>>> {
    let cfg = &app.engine.cfg;
    if cfg.desktop_token.is_none() {
        return Err(ApiError::not_found());
    }
    if fixed_by_env() {
        return Err(ApiError::bad_request(crate::msg!(
            "server_desktop_folderFixed"
        )));
    }
    if app.engine.extraction_running() {
        return Err(ApiError::bad_request(crate::msg!(
            "server_desktop_folderBusy"
        )));
    }
    let chosen = body
        .path
        .filter(|p| !p.trim().is_empty())
        .map(|p| lexical(Path::new(p.trim())));
    let dir = match &chosen {
        Some(dir) => dir.clone(),
        None => default_dir()?,
    };
    let home = super::paths::home()?;
    check(&dir, &home, &[&cfg.config_dir, &cfg.tmp_dir]).map_err(ApiError::bad_request)?;
    let ready = dir.clone();
    tokio::task::spawn_blocking(move || prepare(&ready))
        .await?
        .map_err(ApiError::bad_request)?;
    write(
        &cfg.config_dir,
        &Stored {
            download_folder: chosen,
        },
    )?;
    tracing::info!("download folder: {}", dir.display());
    app.engine.set_done_dir(dir);
    Ok(Json(view(&app)))
}

/// `POST /api/desktop/open-folder`: shows the download folder in the file manager.
pub async fn open(State(app): State<Arc<App>>) -> ApiResult<axum::http::StatusCode> {
    if app.engine.cfg.desktop_token.is_none() {
        return Err(ApiError::not_found());
    }
    let dir = app.engine.done_dir();
    if !super::window::launch(&"xdg-open".into(), &[dir.into_os_string()]) {
        return Err(ApiError::bad_request(crate::msg!(
            "server_desktop_openFailed"
        )));
    }
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_refuses_folders_that_are_too_wide_or_haul_s_own() {
        let home = Path::new("/home/ana");
        let data = Path::new("/home/ana/.local/share/haul");
        let tmp = Path::new("/home/ana/.local/share/haul/tmp");
        let own = [data, tmp];
        assert!(check(Path::new("/media/disk/Haul"), home, &own).is_ok());
        assert!(check(Path::new("/home/ana/Videos"), home, &own).is_ok());
        assert!(check(Path::new("Videos"), home, &own).is_err());
        assert!(check(Path::new("/"), home, &own).is_err());
        assert!(check(home, home, &own).is_err());
        assert!(check(Path::new("/home/ana/.local/share/haul/done"), home, &own).is_err());
        assert!(check(Path::new("/home/ana/.local/share"), home, &own).is_err());
    }

    #[test]
    fn check_sees_through_dot_dot() {
        let home = Path::new("/home/ana");
        let data = Path::new("/home/ana/.local/share/haul");
        let own = [data];
        // `..` names the home folder or Haul's data folder all the same.
        assert!(check(Path::new("/home/ana/Videos/.."), home, &own).is_err());
        assert!(check(
            Path::new("/home/ana/Videos/../.local/share/haul/done"),
            home,
            &own
        )
        .is_err());
    }

    #[test]
    fn check_sees_through_a_symlinked_home() {
        // Fedora Atomic: `/home` links to `/var/home`, so one folder has two names.
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("var/home/ana");
        std::fs::create_dir_all(real.join(".local/share/haul")).unwrap();
        let alias = root.path().join("home");
        std::os::unix::fs::symlink(root.path().join("var/home"), &alias).unwrap();
        let home = alias.join("ana");
        let data = home.join(".local/share/haul");
        let own = [data.as_path()];
        assert!(check(&real, &home, &own).is_err());
        assert!(check(&real.join(".local/share/haul/done"), &home, &own).is_err());
        assert!(check(&real.join(".local/share"), &home, &own).is_err());
        let real_data = real.join(".local/share/haul");
        assert!(check(&home, &real, &[&real_data]).is_err());
        assert!(check(&home.join(".local/share/haul/new"), &real, &[&real_data]).is_err());
        assert!(check(&real.join("Videos/Haul"), &home, &own).is_ok());
    }

    #[test]
    fn check_refuses_the_folder_that_holds_a_symlinked_data_folder() {
        // The data folder may itself be a link to another disk: choosing the folder that holds
        // the link would put Haul's own folder inside the download folder.
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home/ana");
        let share = home.join(".local/share");
        std::fs::create_dir_all(&share).unwrap();
        let elsewhere = root.path().join("disk/haul");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let data = share.join("haul");
        std::os::unix::fs::symlink(&elsewhere, &data).unwrap();
        assert!(check(&share, &home, &[&data]).is_err());
        assert!(check(&home.join(".local"), &home, &[&data]).is_err());
    }

    #[test]
    fn the_choice_is_kept_in_the_data_folder() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(stored(data.path()), None);
        let chosen = PathBuf::from("/media/disk/Haul");
        write(
            data.path(),
            &Stored {
                download_folder: Some(chosen.clone()),
            },
        )
        .unwrap();
        assert_eq!(stored(data.path()), Some(chosen));
        write(data.path(), &Stored::default()).unwrap();
        assert_eq!(stored(data.path()), None);
    }

    #[test]
    fn prepare_creates_the_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a/b");
        prepare(&dir).unwrap();
        assert!(dir.is_dir());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}
