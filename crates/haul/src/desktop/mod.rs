//! Desktop mode: `haul desktop`, what the AppImage starts. Haul on the user's own computer,
//! for one person, next to the server mode (Docker, systemd), which stays the default.
//!
//! - Data in `$XDG_DATA_HOME/haul` (`~/.local/share/haul`), finished downloads in the user's
//!   download folder (`xdg-user-dir DOWNLOAD`) under `Haul` or the folder chosen in the settings
//!   (folder.rs); `HAUL_*` variables still win.
//! - Listens on 127.0.0.1 only, from port 8080 (`--port`, or the port of `HAUL_LISTEN`) to the
//!   next free one. There is no login to create: the window logs in with a token that only this
//!   user can read (`instance.json`, mode 0600), and every API route still needs that session.
//! - One instance per data folder (a lock on `haul.lock`): a second start only opens the
//!   window of the running one.
//! - The window is a Chromium browser in app mode, else the default browser (window.rs).
//!   Closing it leaves Haul running; `--hidden` starts without one (autostart, autostart.rs).
//! - Copied hoster links land in the Linksammler (clipboard/).

pub mod autostart;
pub mod clipboard;
pub mod folder;
mod instance;
pub(crate) mod paths;
mod window;

#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};

use crate::config::{Config, Defaults};

/// **Quit Haul** in the settings: ends the desktop's Haul as SIGTERM would.
static QUIT: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Resolves when the window asked Haul to quit (desktop mode only).
pub async fn quit_requested() {
    QUIT.notified().await;
}

/// `POST /api/desktop/quit`: shuts Haul down, saving the progress of running downloads.
pub async fn quit(
    axum::extract::State(app): axum::extract::State<std::sync::Arc<crate::api::App>>,
) -> crate::api::ApiResult<axum::http::StatusCode> {
    if app.engine.cfg.desktop_token.is_none() {
        return Err(crate::api::ApiError::not_found());
    }
    tracing::info!("quit from the window");
    QUIT.notify_one();
    Ok(axum::http::StatusCode::ACCEPTED)
}

/// The routes of the desktop mode under `/api/desktop`; each answers 404 on a server.
pub fn routes() -> axum::Router<std::sync::Arc<crate::api::App>> {
    use axum::routing::{post, put};
    axum::Router::new()
        .route("/desktop/autostart", put(autostart::put))
        .route("/desktop/quit", post(quit))
        .route("/desktop/download-folder", put(folder::put))
        .route("/desktop/open-folder", post(folder::open))
        .route("/desktop/clipboard", put(clipboard::put))
}

/// The first port tried when neither `--port` nor `HAUL_LISTEN` names one.
const DEFAULT_PORT: u16 = 8080;

#[derive(Debug, Default, PartialEq)]
struct Args {
    /// Start without a window (autostart at login).
    hidden: bool,
    port: Option<u16>,
    version: bool,
}

fn parse_args(args: &[String]) -> Result<Args> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--hidden" => out.hidden = true,
            "--version" => out.version = true,
            "--port" => {
                let v = it.next().context("--port needs a number")?;
                out.port = Some(v.parse().with_context(|| format!("--port {v}"))?);
            }
            other => match other.strip_prefix("--port=") {
                Some(v) => out.port = Some(v.parse().with_context(|| format!("--port {v}"))?),
                None => bail!("unknown option {other}; haul desktop [--hidden] [--port N]"),
            },
        }
    }
    Ok(out)
}

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// The data folder: `HAUL_CONFIG_DIR`, else `$XDG_DATA_HOME/haul`.
fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = env("HAUL_CONFIG_DIR") {
        return Ok(dir.into());
    }
    Ok(paths::data_dir(&paths::home()?, env("XDG_DATA_HOME")))
}

/// The configuration of the desktop: its folders as defaults under the environment variables,
/// a stored secret, and always 127.0.0.1.
fn config(data: &std::path::Path) -> Result<Config> {
    let done_dir = match folder::stored(data) {
        Some(dir) => dir,
        None => folder::default_dir()?,
    };
    let defaults = Defaults {
        config_dir: data.to_path_buf(),
        tmp_dir: data.join("tmp"),
        done_dir,
        listen: (Ipv4Addr::LOCALHOST, DEFAULT_PORT).into(),
        app_secret: Some(crate::app_secret::stored_or_new(data)?),
    };
    let mut cfg = Config::from_env_with(defaults)?;
    cfg.listen = on_loopback(cfg.listen);
    Ok(cfg)
}

/// The desktop listens on 127.0.0.1 only, whatever address `HAUL_LISTEN` names: without a login
/// to create, nothing may answer from the network.
fn on_loopback(listen: SocketAddr) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, listen.port()))
}

pub async fn main(args: &[String]) -> Result<()> {
    let args = parse_args(args)?;
    if args.version {
        println!("haul {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let data = data_dir()?;
    std::fs::create_dir_all(&data).with_context(|| format!("creating {}", data.display()))?;
    let Some(lock) = instance::lock(&data)? else {
        if args.hidden {
            // Autostart while Haul runs already: nothing to start, no window to show
            tracing::info!("Haul is running already");
            return Ok(());
        }
        let running = instance::Running::wait_for(&data).await?;
        tracing::info!("Haul is running already on port {}", running.port);
        window::open(&running.url(), &data);
        return Ok(());
    };
    // Left by a Haul that did not shut down: a second start would read its token
    instance::Running::remove(&data);
    let mut cfg = config(&data)?;
    let listener = instance::bind(args.port.unwrap_or(cfg.listen.port())).await?;
    cfg.listen = listener.local_addr()?;
    let running = instance::Running {
        port: cfg.listen.port(),
        token: crate::crypto::random_token(),
    };
    running.write(&data)?;
    cfg.desktop_token = Some(running.token.clone());
    if !args.hidden {
        window::open(&running.url(), &data);
    }
    let result = crate::serve(cfg, listener).await;
    instance::Running::remove(&data);
    drop(lock);
    result
}
