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
use tokio::sync::{mpsc, oneshot};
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
/// The same after one that could not be sent: with a service that does not answer, each takes long
/// and holds up the other messages.
const CAPTCHA_RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
/// Names listed in one message.
const LINES: usize = 5;
/// Characters of a line: Telegram takes 4096 in a message, ntfy as many bytes.
const LINE_LENGTH: usize = 200;
/// How long a stop waits for what is not sent yet.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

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
            .map(|line| short(&i18n::render(line, lang)))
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

/// The first line of `text`, of limited length and without links: a direct link can hold a token.
fn short(text: &str) -> String {
    let words = text.lines().next().unwrap_or_default().split(' ');
    let words: Vec<_> = words.map(without_link).collect();
    let line = words.join(" ");
    match line.char_indices().nth(LINE_LENGTH) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// `(https://host/path?token=1)` → `(https://host/…`
fn without_link(word: &str) -> String {
    let Some(host) = word.find("://").map(|at| at + 3) else {
        // The rest of an address with a space in it, or one without `https://`.
        return match word.split_once('?') {
            Some((path, query)) if query.contains('=') => format!("{path}?…"),
            _ => word.to_string(),
        };
    };
    // A login stands before the host.
    let end = word[host..].find(['/', '?', '#']).map(|at| host + at);
    let login = word[host..end.unwrap_or(word.len())].rfind('@');
    let start = login.map_or(host, |at| host + at + 1);
    let rest = if end.is_some() { "/…" } else { "" };
    let end = end.unwrap_or(word.len());
    format!("{}{}{rest}", &word[..host], &word[start..end])
}

enum Item {
    Note(Note),
    /// Send what waits now and answer.
    Flush(oneshot::Sender<()>),
}

pub struct Notifier(Arc<Inner>);

struct Inner {
    db: Db,
    secrets: SecretBox,
    client: Client,
    /// Telegram's Bot API; a test puts its own server here.
    telegram: String,
    queue: mpsc::UnboundedSender<Item>,
    /// Why the last message could not be sent, for the settings page, and the settings it was sent
    /// with: it says nothing about others.
    error: Mutex<Option<(String, String)>>,
}

impl Notifier {
    pub fn new(db: Db, secrets: SecretBox) -> Self {
        // A redirect would turn the message into a plain look at another page, whose answer
        // counts as "sent", and tell that server the bot's token.
        let client = crate::release::own_client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTP client");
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
            let _ = self.0.queue.send(Item::Note(note));
        }
    }

    /// Sends what still waits for its window, before Haul stops.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        let _ = self.0.queue.send(Item::Flush(done));
        let _ = tokio::time::timeout(FLUSH_TIMEOUT, wait).await;
    }
}

/// Collects what happens at about the same time and sends it. Ends with the `Notifier`.
async fn collect(inner: Weak<Inner>, mut items: mpsc::UnboundedReceiver<Item>) {
    let mut waiting: Vec<Note> = Vec::new();
    let mut due = Instant::now();
    let mut next_captcha = Instant::now();
    loop {
        let item = tokio::select! {
            item = items.recv() => match item {
                Some(item) => Some(item),
                None => return,
            },
            () = tokio::time::sleep_until(due), if !waiting.is_empty() => None,
        };
        let Some(inner) = inner.upgrade() else { return };
        match item {
            None => inner.tell_all(std::mem::take(&mut waiting)).await,
            Some(Item::Flush(done)) => {
                inner.tell_all(std::mem::take(&mut waiting)).await;
                let _ = done.send(());
            }
            Some(Item::Note(note)) if note.kind != Kind::Captcha => {
                if waiting.is_empty() {
                    due = Instant::now() + WINDOW;
                }
                waiting.push(note);
            }
            Some(Item::Note(note)) => {
                if Instant::now() >= next_captcha {
                    let sent = inner.tell(Kind::Captcha, &[&note.line]).await;
                    let pause = if sent { CAPTCHA_PAUSE } else { CAPTCHA_RETRY };
                    next_captcha = Instant::now() + pause;
                }
            }
        }
    }
}

impl Inner {
    async fn tell_all(&self, notes: Vec<Note>) {
        for kind in [Kind::Finished, Kind::Failed] {
            let notes = notes.iter().filter(|n| n.kind == kind);
            let lines: Vec<&str> = notes.map(|n| n.line.as_str()).collect();
            if !lines.is_empty() {
                self.tell(kind, &lines).await;
            }
        }
    }

    /// Whether the message was sent.
    async fn tell(&self, kind: Kind, lines: &[&str]) -> bool {
        let config = match settings::load(&self.db, &self.secrets).await {
            Ok(Some(config)) if config.wants(kind) => config,
            Ok(_) => return false,
            Err(e) => {
                tracing::warn!("notification settings unreadable: {e:#}");
                return false;
            }
        };
        let message = Message::new(kind, lines, &config.lang);
        self.send(&config, &message).await.is_ok()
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
        *self.error.lock().unwrap() = result.clone().err().map(|e| (config.row.clone(), e));
        result
    }
}
