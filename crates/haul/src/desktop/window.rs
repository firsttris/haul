//! The window: the web UI in a Chromium browser's app mode (`--app=URL`: no address bar, no
//! tabs, its own entry in the taskbar), else as a tab in the default browser (`xdg-open`).
//! Any installed Chromium browser does, also as Flatpak or Snap; those last, because under
//! Wayland they announce their own app id and the taskbar shows their icon. The window has its
//! own profile in the data folder: it keeps size, position and the login, apart from the
//! user's browser. Closing it leaves Haul running.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Window class under X11 (`--class`), the same as `StartupWMClass` in the desktop file (packaging/appimage).
pub const WINDOW_CLASS: &str = "Haul";

/// Chromium browsers installed from packages, best first.
const BROWSERS: &[&str] = &[
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/opt/google/chrome/chrome",
    "/usr/bin/microsoft-edge",
    "/usr/bin/microsoft-edge-stable",
    "/usr/bin/brave-browser",
    "/usr/bin/brave",
    "/usr/bin/vivaldi",
    "/usr/bin/vivaldi-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
];

/// Chromium browsers as Flatpak.
const FLATPAKS: &[&str] = &[
    "com.google.Chrome",
    "com.microsoft.Edge",
    "com.brave.Browser",
    "com.vivaldi.Vivaldi",
    "org.chromium.Chromium",
    "io.github.ungoogled_software.ungoogled_chromium",
];

/// Chromium as Snap (Ubuntu's `chromium-browser` is a wrapper that starts it).
const SNAP: &str = "/snap/bin/chromium";

/// The window's profile in the data folder.
const PROFILE: &str = "window";
/// The page the window opens first, in its profile: it passes the address with the token on.
/// Every local user can read a process's command line (`ps`), only this user the page (0600).
const LAUNCHER: &str = "open.html";
/// The profile of a Flatpak or Snap browser, in the one folder it may write to.
const SANDBOX_PROFILE: &str = "haul-window";

/// `file://` address of the launcher page in `profile`.
fn launcher_url(profile: &Path) -> String {
    let page = profile.join(LAUNCHER);
    let page = std::path::absolute(&page).unwrap_or(page);
    url::Url::from_file_path(&page)
        .map_or_else(|()| format!("file://{}", page.display()), |u| u.to_string())
}

/// The launcher page: goes on to `url` without keeping itself in the history.
fn launcher_page(url: &str) -> String {
    let target = serde_json::to_string(url).unwrap_or_default();
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"no-referrer\">\
         <title>Haul</title><script>location.replace({target})</script>\n"
    )
}

fn app_args(profile: &Path) -> Vec<OsString> {
    let mut dir = OsString::from("--user-data-dir=");
    dir.push(profile);
    vec![
        format!("--app={}", launcher_url(profile)).into(),
        dir,
        format!("--class={WINDOW_CLASS}").into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        // Wide enough for the download table beside the sidebar (about 1330 px), so it does
        // not scroll sideways; Chrome keeps it within a smaller screen
        "--window-size=1440,900".into(),
        // Chrome for Testing would show its bar "only for automated tests"
        "--disable-infobars".into(),
    ]
}

/// What the system offers to start a browser window from.
pub struct System<'a> {
    pub exists: &'a dyn Fn(&Path) -> bool,
    /// Ubuntu's `chromium-browser` is a shell script that runs the Snap.
    pub is_snap_wrapper: &'a dyn Fn(&Path) -> bool,
    pub flatpaks: &'a dyn Fn() -> Vec<String>,
    pub home: PathBuf,
    /// `HAUL_BROWSER`: this browser, whatever is installed.
    pub browser: Option<PathBuf>,
}

/// The launcher page to write before the window starts: its file and its content.
pub type Launcher = (PathBuf, String);

/// The command for the window and its launcher page, or `None` when there is no Chromium
/// browser. `url` (with the token) is only in the page, not on the command line.
pub fn command(
    url: &str,
    data: &Path,
    sys: &System,
) -> Option<(OsString, Vec<OsString>, Launcher)> {
    let launcher = |profile: &Path| (profile.join(LAUNCHER), launcher_page(url));
    let profile = data.join(PROFILE);
    if let Some(b) = &sys.browser {
        return Some((b.into(), app_args(&profile), launcher(&profile)));
    }
    let installed = BROWSERS
        .iter()
        .map(Path::new)
        .find(|p| (sys.exists)(p) && !(sys.is_snap_wrapper)(p));
    if let Some(path) = installed {
        return Some((path.into(), app_args(&profile), launcher(&profile)));
    }
    let flatpaks = (sys.flatpaks)();
    if let Some(id) = FLATPAKS.iter().find(|id| flatpaks.iter().any(|f| f == *id)) {
        let profile = sys
            .home
            .join(".var/app")
            .join(id)
            .join("data")
            .join(SANDBOX_PROFILE);
        let mut args: Vec<OsString> = vec!["run".into(), (*id).into()];
        args.extend(app_args(&profile));
        return Some(("flatpak".into(), args, launcher(&profile)));
    }
    if (sys.exists)(Path::new(SNAP)) {
        // A Snap may write only to its own folder in the home
        let profile = sys.home.join("snap/chromium/common").join(SANDBOX_PROFILE);
        return Some((SNAP.into(), app_args(&profile), launcher(&profile)));
    }
    None
}

fn is_snap_wrapper(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        bytes.starts_with(b"#!") && bytes.len() < 64 * 1024 && {
            let text = String::from_utf8_lossy(&bytes);
            text.contains("/snap/bin/") || text.contains("snap run")
        }
    })
}

fn installed_flatpaks() -> Vec<String> {
    Command::new("flatpak")
        .args(["list", "--app", "--columns=application"])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Starts a program apart from Haul (own process group, no terminal) and reaps it when it ends.
pub(super) fn launch(program: &OsString, args: &[OsString]) -> bool {
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(e) => {
            tracing::warn!("cannot start {}: {e}", program.to_string_lossy());
            false
        }
    }
}

/// Writes the launcher page into the window's profile, readable only by the user.
fn write_launcher((file, page): &Launcher) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(profile) = file.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(profile)?;
    }
    super::paths::write_private(file, page)
}

/// Opens the UI: as a window when there is a Chromium browser, else in the default browser.
pub fn open(url: &str, data: &Path) {
    let home = super::paths::home().unwrap_or_default();
    let sys = System {
        exists: &|p| p.is_file(),
        is_snap_wrapper: &is_snap_wrapper,
        flatpaks: &installed_flatpaks,
        home,
        browser: std::env::var_os("HAUL_BROWSER")
            .filter(|b| !b.is_empty())
            .map(PathBuf::from),
    };
    if let Some((program, args, launcher)) = command(url, data, &sys) {
        let page = write_launcher(&launcher);
        if let Err(e) = &page {
            tracing::warn!("cannot write the window's start page: {e:#}");
        }
        if page.is_ok() && launch(&program, &args) {
            tracing::info!("window opened with {}", program.to_string_lossy());
            return;
        }
    }
    if !launch(&"xdg-open".into(), &[url.into()]) {
        // The address without the token: the login comes from the window only
        let address = url.split('#').next().unwrap_or(url);
        tracing::warn!("no browser found, open {address} yourself");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sys<'a>(
        exists: &'a dyn Fn(&Path) -> bool,
        flatpaks: &'a dyn Fn() -> Vec<String>,
    ) -> System<'a> {
        System {
            exists,
            is_snap_wrapper: &|p| p == Path::new("/usr/bin/chromium-browser"),
            flatpaks,
            home: "/home/ana".into(),
            browser: None,
        }
    }

    fn args(cmd: &(OsString, Vec<OsString>, Launcher)) -> Vec<String> {
        cmd.1
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    const URL: &str = "http://127.0.0.1:8080/#desktop=t";

    #[test]
    fn installed_chrome_opens_in_app_mode_with_own_profile() {
        let exists = |p: &Path| p == Path::new("/usr/bin/chromium");
        let cmd = command(URL, Path::new("/d"), &sys(&exists, &Vec::new)).unwrap();
        assert_eq!(cmd.0, "/usr/bin/chromium");
        let a = args(&cmd);
        assert!(
            a.contains(&"--app=file:///d/window/open.html".to_string()),
            "{a:?}"
        );
        // The launcher page in the profile goes on to the address with the token
        assert_eq!(cmd.2 .0, Path::new("/d/window/open.html"));
        assert!(
            cmd.2 .1.contains(&format!("location.replace(\"{URL}\")")),
            "{}",
            cmd.2 .1
        );
        assert!(
            a.contains(&"--user-data-dir=/d/window".to_string()),
            "{a:?}"
        );
        assert!(a.contains(&"--class=Haul".to_string()), "{a:?}");
    }

    #[test]
    fn flatpak_gets_its_profile_in_its_own_folder() {
        let flatpaks = || vec!["org.mozilla.firefox".into(), "com.brave.Browser".into()];
        let cmd = command(URL, Path::new("/d"), &sys(&|_| false, &flatpaks)).unwrap();
        assert_eq!(cmd.0, "flatpak");
        let a = args(&cmd);
        assert_eq!(&a[..2], ["run", "com.brave.Browser"]);
        assert!(a.contains(
            &"--user-data-dir=/home/ana/.var/app/com.brave.Browser/data/haul-window".to_string()
        ));
    }

    #[test]
    fn snap_wrapper_is_skipped_for_the_snap() {
        let exists = |p: &Path| p == Path::new("/usr/bin/chromium-browser") || p == Path::new(SNAP);
        let cmd = command(URL, Path::new("/d"), &sys(&exists, &Vec::new)).unwrap();
        assert_eq!(cmd.0, SNAP);
        assert!(args(&cmd)
            .contains(&"--user-data-dir=/home/ana/snap/chromium/common/haul-window".to_string()));
    }

    #[test]
    fn without_chromium_there_is_no_window_command() {
        let flatpaks = || vec!["org.mozilla.firefox".into()];
        assert!(command(URL, Path::new("/d"), &sys(&|_| false, &flatpaks)).is_none());
    }

    /// Every local user reads a process's command line (`ps`, `/proc/<pid>/cmdline`) as long as
    /// the browser runs: the token that logs in to 127.0.0.1 must not be on it.
    #[test]
    fn window_command_line_does_not_carry_the_token() {
        let url = "http://127.0.0.1:8080/#desktop=0123456789abcdef";
        let exists = |p: &Path| p == Path::new("/usr/bin/chromium");
        let flatpaks = || vec!["com.brave.Browser".into()];
        for (exists, flatpaks) in [
            (
                &exists as &dyn Fn(&Path) -> bool,
                &Vec::new as &dyn Fn() -> Vec<String>,
            ),
            (&|_: &Path| false, &flatpaks),
            (&|p: &Path| p == Path::new(SNAP), &Vec::new),
        ] {
            let cmd = command(url, Path::new("/d"), &sys(exists, flatpaks)).unwrap();
            let a = args(&cmd);
            assert!(
                !a.iter().any(|arg| arg.contains("0123456789abcdef")),
                "{a:?}"
            );
        }
    }

    #[test]
    fn launcher_page_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("window").join(LAUNCHER);
        write_launcher(&(file.clone(), launcher_page(URL))).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains(URL));
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file), 0o600);
        assert_eq!(mode(&dir.path().join("window")), 0o700);
    }

    #[test]
    fn haul_browser_wins() {
        let mut s = sys(&|_| true, &Vec::new);
        s.browser = Some("/opt/pw/chrome".into());
        assert_eq!(
            command(URL, Path::new("/d"), &s).unwrap().0,
            "/opt/pw/chrome"
        );
    }
}
