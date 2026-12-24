//! Notifications on the phone: through ntfy or a Telegram bot, for packages that are done,
//! failures and waiting captchas. They come from the same events as the scripts'
//! (`scripts/hooks.rs`), in the background: one that cannot be sent changes nothing else.

mod api;
mod send;
mod settings;
#[cfg(test)]
mod tests;

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use reqwest::Client;
use tokio::sync::mpsc;
use tokio::time::Instant;

pub use api::routes;
pub use settings::SETTING;

use crate::crypto::SecretBox;
use crate::db::Db;
use crate::i18n;
use crate::scripts::{Event, Payload};
use settings::Config;

/// What happens within this time comes as one message, so a package of dead links is not a
/// message per link. A captcha does not wait: Haul does not wait long for its answer either.
const WINDOW: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
/// The next captcha is told only after this time: who solves them sees the others in Haul.
const CAPTCHA_PAUSE: Duration = Duration::from_secs(60);
/// Names listed in one message.
const LINES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Finished,
    Failed,
    Captcha,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Finished, Kind::Failed, Kind::Captcha];

    /// Its name in the settings.
    fn name(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Captcha => "captcha",
        }
    }

    fn of(event: Event) -> Option<Self> {
        match event {
            Event::PackageFinished => Some(Self::Finished),
            Event::DownloadFailed | Event::ExtractFailed => Some(Self::Failed),
            Event::CaptchaWaiting => Some(Self::Captcha),
            _ => None,
        }
    }

    fn title(self, count: usize) -> String {
        match (self, count) {
            (Self::Finished, 1) => crate::msg!("server_notify_finished"),
            (Self::Finished, n) => crate::msg!("server_notify_finishedMany", n = n),
            (Self::Failed, 1) => crate::msg!("server_notify_failed"),
            (Self::Failed, n) => crate::msg!("server_notify_failedMany", n = n),
            (Self::Captcha, _) => crate::msg!("server_notify_captcha"),
        }
    }
}

struct Note {
    kind: Kind,
    line: String,
}

impl Note {
    fn new(payload: &Payload) -> Option<Self> {
        let kind = Kind::of(Event::parse(payload.event)?)?;
        let file = payload.file.as_ref().map(|f| f.name.as_str());
        let package = payload.package.as_ref().map(|p| p.name.as_str());
        let name = file.or(package);
        let detail = match &payload.captcha {
            Some(captcha) => Some(captcha.host.as_str()),
            None => payload.message.as_deref(),
        };
        let line = match (name, detail) {
            (Some(name), Some(detail)) => format!("{name}: {detail}"),
            (one, other) => one.or(other)?.to_string(),
        };
        Some(Self { kind, line })
    }
}

/// A message as it is sent, in the language of the settings.
struct Message {
    title: String,
    text: String,
}

impl Message {
    fn new(kind: Kind, lines: &[&str], lang: &str) -> Self {
        let mut text: Vec<String> = lines
            .iter()
            .take(LINES)
            .map(|line| i18n::render(line, lang))
            .collect();
        if lines.len() > LINES {
            let more = crate::msg!("server_notify_more", n = lines.len() - LINES);
            text.push(i18n::render(&more, lang));
        }
        Self {
            title: format!("Haul: {}", i18n::render(&kind.title(lines.len()), lang)),
            text: text.join("\n"),
        }
    }
}

pub struct Notifier(Arc<Inner>);

struct Inner {
    db: Db,
    secrets: SecretBox,
    client: Client,
    /// Telegram's Bot API; a test puts its own server here.
    telegram: String,
    queue: mpsc::UnboundedSender<Note>,
    /// Why the last message could not be sent, for the settings page.
    error: Mutex<Option<String>>,
}

impl Notifier {
    pub fn new(db: Db, secrets: SecretBox, client: Client) -> Self {
        Self::with_telegram(db, secrets, client, send::TELEGRAM.into())
    }

    fn with_telegram(db: Db, secrets: SecretBox, client: Client, telegram: String) -> Self {
        let (queue, notes) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            db,
            secrets,
            client,
            telegram,
            queue,
            error: Mutex::default(),
        });
        tokio::spawn(collect(Arc::downgrade(&inner), notes));
        Self(inner)
    }

    pub fn event(&self, payload: &Payload) {
        if let Some(note) = Note::new(payload) {
            let _ = self.0.queue.send(note);
        }
    }
}

/// Collects what happens at about the same time and sends it. Ends with the `Notifier`.
async fn collect(inner: Weak<Inner>, mut notes: mpsc::UnboundedReceiver<Note>) {
    let mut waiting: Vec<Note> = Vec::new();
    let mut due = Instant::now();
    let mut last_captcha: Option<Instant> = None;
    loop {
        let note = tokio::select! {
            note = notes.recv() => match note {
                Some(note) => note,
                None => return,
            },
            () = tokio::time::sleep_until(due), if !waiting.is_empty() => {
                let Some(inner) = inner.upgrade() else { return };
                for kind in [Kind::Finished, Kind::Failed] {
                    let lines: Vec<&str> =
                        waiting.iter().filter(|n| n.kind == kind).map(|n| n.line.as_str()).collect();
                    inner.tell(kind, &lines).await;
                }
                waiting.clear();
                continue;
            }
        };
        if note.kind != Kind::Captcha {
            if waiting.is_empty() {
                due = Instant::now() + WINDOW;
            }
            waiting.push(note);
        } else if last_captcha.is_none_or(|at| at.elapsed() > CAPTCHA_PAUSE) {
            let Some(inner) = inner.upgrade() else { return };
            last_captcha = Some(Instant::now());
            inner.tell(Kind::Captcha, &[&note.line]).await;
        }
    }
}

impl Inner {
    async fn tell(&self, kind: Kind, lines: &[&str]) {
        if lines.is_empty() {
            return;
        }
        let config = match settings::load(&self.db, &self.secrets).await {
            Ok(Some(config)) if config.wants(kind) => config,
            Ok(_) => return,
            Err(e) => return tracing::warn!("notification settings unreadable: {e:#}"),
        };
        let message = Message::new(kind, lines, &config.lang);
        let _ = self.send(&config, &message).await;
    }

    /// Sends it, a second time if the first try fails, and remembers why it could not be sent.
    async fn send(&self, config: &Config, message: &Message) -> Result<(), String> {
        let mut result = send::send(&self.client, &self.telegram, config, message).await;
        if result.is_err() {
            tokio::time::sleep(Duration::from_secs(1)).await;
            result = send::send(&self.client, &self.telegram, config, message).await;
        }
        if let Err(e) = &result {
            tracing::warn!("notification: {}", i18n::plain(e));
        }
        *self.error.lock().unwrap() = result.clone().err();
        result
    }
}
