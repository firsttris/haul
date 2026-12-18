//! Desktop mode: links copied anywhere land in the Linksammler, as in JDownloader. Only links
//! a hoster plugin answers for are taken; any other text (a password, a message) is read,
//! looked through and dropped at once, never stored and never logged.
//!
//! The clipboard is followed through events, not by asking in a loop:
//! - Wayland with `ext-data-control` or `wlr-data-control` (KDE Plasma, Sway, Hyprland,
//!   COSMIC, …): wayland.rs.
//! - X11, and Xwayland where a Wayland desktop offers no data-control (GNOME): XFixes
//!   selection events, x11.rs.
//!
//! Where neither works, the setting says why, and Haul runs on as before.

mod links;
#[cfg(target_os = "linux")]
mod read;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::api::{ApiError, ApiResult, App};
use crate::engine::{AddLinks, Engine};
use crate::events::Event;

/// Settings key; on unless the user turned it off.
const SETTING: &str = "desktop.clipboard";

/// Whether to read the clipboard at all: off, a copy is not even fetched.
static ENABLED: AtomicBool = AtomicBool::new(false);
static STATUS: Mutex<Status> = Mutex::new(Status::Starting);

/// How the clipboard is followed, for the setting.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Starting,
    /// Through `wayland` (data-control) or `x11` (XFixes, also on Xwayland).
    Watching {
        via: &'static str,
    },
    /// Not possible here; `reason` is a message for the UI.
    Unavailable {
        reason: String,
    },
}

/// What a watcher hands on: the text of a new copy.
pub(crate) type Sink = mpsc::Sender<String>;

pub(crate) fn wanted() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn set_status(s: Status) {
    *STATUS.lock().unwrap() = s;
}

/// Starts following the clipboard (desktop mode). Its own thread waits for the events, so
/// nothing runs while nothing is copied.
pub async fn start(engine: Arc<Engine>) {
    let on = crate::db::get_setting(&engine.db, SETTING)
        .await
        .ok()
        .flatten()
        .is_none_or(|v| v != "off");
    ENABLED.store(on, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<String>(8);
    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || set_status(watch(&tx)))
        .ok();
    tokio::spawn(async move {
        let mut last = links::LastCopy::default();
        while let Some(text) = rx.recv().await {
            // Turned off between the copy and here
            if !wanted() {
                continue;
            }
            if let Err(e) = take(&engine, &text, &mut last).await {
                tracing::warn!("clipboard: {e:#}");
            }
        }
    });
}

/// Tries Wayland's data-control first, then X11; returns when neither (or no longer) works.
#[cfg(target_os = "linux")]
fn watch(tx: &Sink) -> Status {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let mut reason = crate::msg!("server_clipboard_noDisplay");
    if wayland {
        match wayland::watch(tx, &|| set_status(Status::Watching { via: "wayland" })) {
            Ok(()) => return gone(),
            Err(e) => {
                tracing::info!("clipboard: Wayland: {e}");
                reason = crate::msg!("server_clipboard_noDataControl");
            }
        }
    }
    if x11 {
        match x11::watch(tx, &|| set_status(Status::Watching { via: "x11" })) {
            Ok(()) => return gone(),
            Err(e) => {
                tracing::info!("clipboard: X11: {e}");
                if !wayland {
                    reason = crate::msg!("server_clipboard_failed", detail = e);
                }
            }
        }
    }
    tracing::info!("clipboard: not watched");
    Status::Unavailable { reason }
}

#[cfg(not(target_os = "linux"))]
fn watch(_: &Sink) -> Status {
    Status::Unavailable {
        reason: crate::msg!("server_clipboard_noDisplay"),
    }
}

/// The desktop session ended under a running Haul.
#[cfg(target_os = "linux")]
fn gone() -> Status {
    tracing::info!("clipboard: the display closed");
    Status::Unavailable {
        reason: crate::msg!("server_clipboard_closed"),
    }
}

/// A new copy: its hoster links that Haul does not know yet go to the Linksammler. Returns how
/// many were added. Only counts are logged, never the text.
pub(crate) async fn take(
    engine: &Arc<Engine>,
    text: &str,
    last: &mut links::LastCopy,
) -> anyhow::Result<usize> {
    if !last.is_new(text) {
        return Ok(0);
    }
    let found = links::hoster_links(text, |l| engine.plugins.find_for(l).is_some());
    let new = links::unknown(&engine.db, found).await?;
    if new.is_empty() {
        return Ok(0);
    }
    let count = new.len();
    engine
        .add_links(AddLinks {
            links: new.join("\n"),
            source: Some("clipboard".into()),
            ..AddLinks::default()
        })
        .await?;
    tracing::info!(count, "clipboard: links added to the Linksammler");
    engine.events.send(Event::Clipboard { links: count });
    Ok(count)
}

/// The setting as the UI shows it; `None` outside the desktop mode.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardView {
    enabled: bool,
    #[serde(flatten)]
    watching: Status,
}

pub fn view(app: &App) -> Option<ClipboardView> {
    app.engine.cfg.desktop_token.as_ref()?;
    Some(ClipboardView {
        enabled: wanted(),
        watching: STATUS.lock().unwrap().clone(),
    })
}

#[derive(Deserialize)]
pub struct Toggle {
    enabled: bool,
}

/// `PUT /api/desktop/clipboard`: turns watching the clipboard on or off (desktop mode only).
pub async fn put(
    State(app): State<Arc<App>>,
    Json(body): Json<Toggle>,
) -> ApiResult<Json<ClipboardView>> {
    if app.engine.cfg.desktop_token.is_none() {
        return Err(ApiError::not_found());
    }
    let value = if body.enabled { "on" } else { "off" };
    crate::db::set_setting(&app.engine.db, SETTING, value).await?;
    ENABLED.store(body.enabled, Ordering::Relaxed);
    app.engine.events.changed(crate::events::Topic::Settings);
    view(&app).map(Json).ok_or_else(ApiError::not_found)
}
