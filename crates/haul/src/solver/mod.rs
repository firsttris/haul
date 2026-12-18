//! Captchas solved by a service before a person is asked (issue #97): 2Captcha, CapSolver,
//! Anti-Captcha, a self-hosted OhMyCaptcha or another service with the same `createTask` API.
//!
//! `Captchas::request` asks here first. Whenever the service cannot help (not set up, the kind
//! not enabled, unsolvable, too slow, the service out), the captcha goes to the person as
//! before, so a download never waits on the service alone. Two brakes keep it cheap:
//!
//! - **Cost brake**: a wrong image answer makes the plugin ask again, and every round costs.
//!   After [`MAX_TRIES`] answers for the same plugin and link, the next captcha goes to the
//!   person. A plugin call that succeeds clears the count.
//! - **Circuit breaker**: a wrong key, no money or a service that does not answer pauses the
//!   solver (until the settings change or the pause ends); Settings → Captchas shows why.

pub mod api;
#[cfg(test)]
mod brake_tests;
mod client;
pub mod presets;
pub mod settings;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::Serialize;

use crate::events::{Events, Topic};
use client::Failure;
pub use client::Solved;
use presets::Preset;

/// Answers per plugin and link before the person is asked.
pub const MAX_TRIES: u32 = 2;
/// How long the cost brake remembers answers for a link.
const BRAKE_WINDOW: Duration = Duration::from_secs(60 * 60);
/// How often the result is asked for (2Captcha wants at least 5 seconds).
const POLL: Duration = Duration::from_secs(5);
/// How long one captcha may take at the service.
const SOLVE_LIMIT: Duration = Duration::from_secs(120);
/// What a plugin call's time limit grows by for the service, on top of the person's
/// `captcha::TIMEOUT`: the solve limit and its requests' own time.
pub const LIMIT: Duration = Duration::from_secs(120 + 60);

/// The service in use.
#[derive(Clone, Debug)]
pub struct Config {
    pub preset: &'static Preset,
    /// `https://api.2captcha.com`, `http://ohmycaptcha:8000`, without a trailing slash.
    pub base: String,
    pub key: String,
    /// The captcha kinds that go to the service; only those the service solves.
    pub kinds: Vec<String>,
}

struct Pause {
    reason: String,
    until: Instant,
    until_ms: i64,
}

#[derive(Default)]
struct Tries {
    count: u32,
    last: Option<Instant>,
    /// The last image answer: reported as wrong when the same link asks again.
    image_task: Option<serde_json::Value>,
}

#[derive(Default)]
struct Inner {
    config: Option<Config>,
    pause: Option<Pause>,
    tries: HashMap<String, Tries>,
    last_error: Option<String>,
    solved: u64,
    failed: u64,
}

pub struct Solver {
    client: Client,
    inner: Mutex<Inner>,
    events: Events,
    poll: Duration,
    limit: Duration,
}

/// The solver's state for Settings → Captchas.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// `off` (not set up), `ready` or `paused`.
    pub status: &'static str,
    pub provider: Option<&'static str>,
    pub kinds: Vec<String>,
    /// Why it is paused.
    pub reason: Option<String>,
    /// Until when (ms).
    pub paused_until: Option<i64>,
    /// The last captcha the service could not solve, and why.
    pub last_error: Option<String>,
    pub solved: u64,
    pub failed: u64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// The key of the cost brake: one plugin working on one link (or logging in, without one).
pub fn tries_key(plugin: &str, link: Option<&str>) -> String {
    format!("{plugin}\n{}", link.unwrap_or_default())
}

impl Solver {
    pub fn new(events: Events) -> Self {
        Self::with_timing(events, POLL, SOLVE_LIMIT)
    }

    pub(crate) fn with_timing(events: Events, poll: Duration, limit: Duration) -> Self {
        Self {
            client: Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()
                .expect("http client"),
            inner: Mutex::default(),
            events,
            poll,
            limit,
        }
    }

    /// Sets the service (`None`: none) and ends a pause: new settings get a new chance.
    pub fn configure(&self, config: Option<Config>) {
        let mut inner = self.inner.lock().unwrap();
        inner.config = config;
        inner.pause = None;
        drop(inner);
        self.events.changed(Topic::Settings);
    }

    /// Ends a pause (**Try again** in the settings).
    pub fn resume(&self) {
        self.inner.lock().unwrap().pause = None;
        self.events.changed(Topic::Settings);
    }

    pub fn config(&self) -> Option<Config> {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn state(&self) -> State {
        let inner = self.inner.lock().unwrap();
        let pause = inner.pause.as_ref().filter(|p| p.until > Instant::now());
        State {
            status: match (&inner.config, pause) {
                (None, _) => "off",
                (Some(_), Some(_)) => "paused",
                (Some(_), None) => "ready",
            },
            provider: inner.config.as_ref().map(|c| c.preset.id),
            kinds: inner
                .config
                .as_ref()
                .map(|c| c.kinds.clone())
                .unwrap_or_default(),
            reason: pause.map(|p| p.reason.clone()),
            paused_until: pause.map(|p| p.until_ms),
            last_error: inner.last_error.clone(),
            solved: inner.solved,
            failed: inner.failed,
        }
    }

    /// Whether `kind` would go to the service now; with the task for it.
    fn task_for(
        &self,
        tries: &str,
        req: &crate::captcha::CaptchaRequest,
        kind: &str,
    ) -> Option<(Config, serde_json::Value, Option<serde_json::Value>)> {
        let mut inner = self.inner.lock().unwrap();
        let config = inner.config.clone()?;
        if !config.kinds.iter().any(|k| k == kind) {
            return None;
        }
        let task = config.preset.task(req, kind)?;
        if inner
            .pause
            .as_ref()
            .is_some_and(|p| p.until > Instant::now())
        {
            return None;
        }
        let t = inner.tries.entry(tries.to_string()).or_default();
        if t.last.is_some_and(|l| l.elapsed() > BRAKE_WINDOW) {
            *t = Tries::default();
        }
        // The same link asks for an image again: the last answer was wrong.
        let wrong = if kind == "image" {
            t.image_task.take()
        } else {
            None
        };
        if t.count >= MAX_TRIES {
            tracing::info!(%kind, "captcha solver: {MAX_TRIES} answers for this link already, asking the person");
            drop(inner);
            self.report_incorrect(&config, wrong);
            return None;
        }
        t.count += 1;
        t.last = Some(Instant::now());
        Some((config, task, wrong))
    }

    /// Reports a wrong answer where the service takes such reports; in the background.
    fn report_incorrect(&self, config: &Config, wrong: Option<serde_json::Value>) {
        if let (Some(task_id), Some(path)) = (wrong, config.preset.report_incorrect) {
            let (client, url, key) = (
                self.client.clone(),
                format!("{}{path}", config.base),
                config.key.clone(),
            );
            tokio::spawn(
                async move { client::report_incorrect(&client, &url, &key, &task_id).await },
            );
        }
    }

    /// The service's answer, or `None` when the person has to solve it. `tries`: see
    /// [`tries_key`].
    pub async fn solve(
        &self,
        tries: &str,
        req: &crate::captcha::CaptchaRequest,
        kind: &str,
    ) -> Option<Solved> {
        let (config, task, wrong) = self.task_for(tries, req, kind)?;
        self.report_incorrect(&config, wrong);
        tracing::info!(%kind, provider = config.preset.id, "captcha goes to the solver");
        let result = client::solve(
            &self.client,
            &config.base,
            &config.key,
            kind,
            task,
            self.poll,
            self.limit,
        )
        .await;
        let mut inner = self.inner.lock().unwrap();
        match result {
            Ok(solved) => {
                inner.solved += 1;
                if kind == "image" {
                    if let Some(t) = inner.tries.get_mut(tries) {
                        t.image_task = solved.task_id.clone();
                    }
                }
                tracing::info!(%kind, "captcha solved by the solver");
                Some(solved)
            }
            Err(Failure::Task(reason)) => {
                inner.failed += 1;
                tracing::warn!(%kind, "captcha solver: {reason}; asking the person");
                inner.last_error = Some(reason);
                drop(inner);
                self.events.changed(Topic::Settings);
                None
            }
            Err(Failure::Service(reason, pause)) => {
                inner.failed += 1;
                tracing::warn!(
                    "captcha solver paused for {} minutes: {reason}",
                    pause.as_secs() / 60
                );
                inner.pause = Some(Pause {
                    reason,
                    until: Instant::now() + pause,
                    until_ms: now_ms() + pause.as_millis() as i64,
                });
                drop(inner);
                self.events.changed(Topic::Settings);
                None
            }
        }
    }

    /// A plugin call succeeded: its answers were right, the cost brake starts again.
    pub fn succeeded(&self, tries: &str) {
        self.inner.lock().unwrap().tries.remove(tries);
    }

    /// The account's balance at the service in use; `Err` with the reason.
    pub async fn balance(&self) -> Result<Option<f64>, String> {
        let config = self.config().ok_or("no solver set up")?;
        if !config.preset.balance {
            return Ok(None);
        }
        match client::balance(&self.client, &config.base, &config.key).await {
            Ok(b) => Ok(Some(b)),
            Err(Failure::Service(reason, _) | Failure::Task(reason)) => Err(reason),
        }
    }
}
