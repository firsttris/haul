//! Start Haul at login (a setting of the desktop, off by default): an entry in
//! `$XDG_CONFIG_HOME/autostart` that starts it without a window (`--hidden`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::api::{ApiError, ApiResult, App};

const ENTRY: &str = "haul.desktop";

fn entry_path() -> anyhow::Result<PathBuf> {
    let home = super::paths::home()?;
    let config = super::paths::config_home(&home, super::env("XDG_CONFIG_HOME"));
    Ok(config.join("autostart").join(ENTRY))
}

/// One argument of `Exec=`, quoted by the Desktop Entry spec: inside quotes `"`, `` ` ``, `$`
/// and `\` take a backslash, which the string escapes double again; `%` is written `%%`.
fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '\\' => out.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The command at login: the AppImage (`$APPIMAGE`, set by its runtime) or this program.
pub fn exec_line(appimage: Option<&str>, exe: &Path) -> String {
    match appimage {
        Some(image) => format!("{} --hidden", quote(image)),
        None => format!("{} desktop --hidden", quote(&exe.to_string_lossy())),
    }
}

pub fn entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Haul\nComment=Download manager, started in the background\n\
         Comment[de]=Download-Manager, im Hintergrund gestartet\nExec={exec}\nIcon=haul\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

pub fn write(path: &Path, enabled: bool) -> anyhow::Result<()> {
    if !enabled {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let appimage = super::env("APPIMAGE").filter(|p| Path::new(p).is_absolute());
    let exe = std::env::current_exe()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, entry(&exec_line(appimage.as_deref(), &exe)))?;
    Ok(())
}

/// Whether the autostart entry is there; `None` outside the desktop mode.
pub fn enabled(app: &App) -> Option<bool> {
    app.engine.cfg.desktop_token.as_ref()?;
    Some(entry_path().is_ok_and(|p| p.is_file()))
}

#[derive(Serialize, Deserialize)]
pub struct Autostart {
    enabled: bool,
}

/// `PUT /api/desktop/autostart`: turns the start at login on or off (desktop mode only).
pub async fn put(
    State(app): State<Arc<App>>,
    Json(body): Json<Autostart>,
) -> ApiResult<Json<Autostart>> {
    if app.engine.cfg.desktop_token.is_none() {
        return Err(ApiError::not_found());
    }
    write(&entry_path()?, body.enabled)?;
    Ok(Json(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_line_quotes_by_the_spec() {
        assert_eq!(
            exec_line(Some("/home/ana/Apps/haul-x86_64.AppImage"), Path::new("/x")),
            "\"/home/ana/Apps/haul-x86_64.AppImage\" --hidden"
        );
        assert_eq!(
            exec_line(None, Path::new("/opt/my apps/haul")),
            "\"/opt/my apps/haul\" desktop --hidden"
        );
        assert_eq!(quote("/a$b\"c%d\\e"), "\"/a\\\\$b\\\\\"c%%d\\\\\\\\e\"");
    }

    #[test]
    fn write_and_remove_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autostart").join(ENTRY);
        write(&path, true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("[Desktop Entry]\n"), "{text}");
        assert!(text.contains("--hidden"), "{text}");
        write(&path, false).unwrap();
        assert!(!path.exists());
        // Off when it is off already
        write(&path, false).unwrap();
    }
}
