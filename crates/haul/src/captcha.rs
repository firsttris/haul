//! Captchas solved by the user in their own browser, like JD's browser solver.
//!
//! reCaptcha, hCaptcha and Turnstile tokens are bound to the hoster's domain, so the widget has
//! to run on the hoster's page. A plugin that meets one calls `ctx.captcha.solve(…)`; the call
//! waits here while the UI offers the captcha. "Solve" opens the hoster page with the challenge
//! in the URL fragment; the userscript `haul-captcha.user.js` (the role of JD's browser
//! extension) replaces the page with the widget and sends the token back with the challenge's
//! one-time secret.
//!
//! Download passwords are asked the same way (JD's `getUserInput("Password?")`): the plugin calls
//! `ctx.password.get()`, the UI shows an input field and answers with the challenge's secret.
//! So are archive passwords that none of the known ones fits (JD's ExtractPasswordDialog).
//!
//! Before a captcha waits for the person, a solving service gets it if one is set up
//! (`solver.rs`); passwords never go there.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::events::{Events, Topic};

mod ended;
pub use ended::Refused;

/// How long a challenge waits for the user (JD's default dialog timeout is similar).
pub const TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Most pictures a grid captcha shows.
pub const MAX_GRID_IMAGES: usize = 36;

/// The kind of an archive password question.
pub const ARCHIVE_PASSWORD: &str = "archive-password";

/// What a plugin asks for (`ctx.captcha.solve`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaRequest {
    /// `recaptcha`, `hcaptcha`, `turnstile`, `image` or `grid`.
    pub kind: String,
    #[serde(default)]
    pub site_key: String,
    /// Image captchas: where the picture is; the host loads it with the plugin's session.
    #[serde(default)]
    pub image_url: Option<String>,
    /// Headers for loading the picture (the plugin's User-Agent).
    #[serde(default)]
    pub headers: std::collections::HashMap<String, String>,
    /// Grid captchas: the pictures to choose from, in order (`image_url` is the example).
    #[serde(default)]
    pub image_urls: Vec<String>,
    /// Grid captchas: pictures per row.
    #[serde(default)]
    pub columns: Option<u32>,
    /// The loaded picture as a `data:` URL, set by the host.
    #[serde(skip)]
    pub image: Option<String>,
    /// The loaded pictures of a grid as `data:` URLs, set by the host.
    #[serde(skip)]
    pub images: Vec<String>,
    /// The page with the captcha: its domain is what the token is bound to.
    pub page_url: String,
    /// reCaptcha Enterprise (another script).
    #[serde(default)]
    pub enterprise: bool,
}

/// A waiting challenge, as the UI sees it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptchaView {
    pub id: String,
    /// Proof for the userscript, which reports without the UI's login.
    pub secret: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub kind: String,
    pub site_key: String,
    pub page_url: String,
    pub host: String,
    pub enterprise: bool,
    /// Image captchas: the picture as a `data:` URL; the user types what it shows. Grid
    /// captchas: the example the user compares the pictures with.
    pub image: Option<String>,
    /// Grid captchas: the pictures as `data:` URLs; the user clicks the matching ones and the
    /// answer is their 1-based positions, `1,3,6`.
    pub images: Vec<String>,
    /// Grid captchas: pictures per row.
    pub columns: Option<u32>,
    /// The link the plugin works on.
    pub link: Option<String>,
    /// The download's name, for a password question.
    pub name: Option<String>,
    /// A password question after a wrong password.
    pub wrong: bool,
    /// The solving service works on it: nobody is asked (yet).
    pub solver: bool,
    pub created_at: i64,
    pub expires_at: i64,
}

struct Pending {
    view: CaptchaView,
    tx: oneshot::Sender<Result<String, String>>,
}

/// A captcha that waits for the person: what the scripts are told (`captcha.waiting`). Not its
/// secret, which would let a script's log answer it.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub kind: String,
    pub host: String,
    pub plugin_id: String,
    /// The link the plugin works on; none for a login.
    pub link: Option<String>,
    pub expires_at: i64,
}

type OnWaiting = Box<dyn Fn(Waiting) + Send + Sync>;

pub struct Captchas {
    pending: Mutex<HashMap<String, Pending>>,
    /// Locked only while `pending` is, so that a question is always in one of the two.
    ended: Mutex<ended::Ended>,
    /// Captchas at the solving service, shown to the UI but not answerable.
    solving: Mutex<HashMap<String, CaptchaView>>,
    events: Events,
    pub solver: std::sync::Arc<crate::solver::Solver>,
    on_waiting: OnceLock<OnWaiting>,
}

/// A solved captcha.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub token: String,
    /// The browser identity the solving service used; the site may bind the token to it.
    pub user_agent: Option<String>,
}

/// Who asks: the plugin and the link of the current call.
#[derive(Clone)]
pub struct Asker {
    pub captchas: std::sync::Arc<Captchas>,
    pub plugin_id: String,
    pub plugin_name: String,
    pub link: Option<String>,
    pub name: Option<String>,
    /// The download password of the call; `None`: the call may not ask for one.
    pub password: Option<Password>,
    /// Given away while a person is asked.
    pub holds: crate::engine::Holds,
}

/// The download password during a plugin call: the saved one, replaced by what the user enters.
/// The caller saves it afterwards if it changed.
#[derive(Clone, Default)]
pub struct Password(std::sync::Arc<Mutex<PasswordState>>);

#[derive(Default)]
struct PasswordState {
    value: Option<String>,
    changed: bool,
}

impl Password {
    pub fn new(saved: Option<String>) -> Self {
        let p = Self::default();
        p.0.lock().unwrap().value = saved.filter(|s| !s.is_empty());
        p
    }

    pub fn get(&self) -> Option<String> {
        self.0.lock().unwrap().value.clone()
    }

    pub fn set(&self, value: Option<String>) {
        let mut s = self.0.lock().unwrap();
        if s.value != value {
            s.value = value;
            s.changed = true;
        }
    }

    /// The password to save, if the call changed it (`Some(None)`: forget it).
    pub fn changed(&self) -> Option<Option<String>> {
        let s = self.0.lock().unwrap();
        s.changed.then(|| s.value.clone())
    }
}

/// A grid answer is the 1-based positions of the chosen pictures: `1,3,6`, each once.
fn grid_answer_fits(answer: &str, pictures: usize) -> bool {
    let mut seen = std::collections::HashSet::new();
    answer.split(',').all(|n| {
        n.parse::<usize>()
            .is_ok_and(|n| (1..=pictures).contains(&n) && seen.insert(n))
    })
}

/// Compares without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

/// Removes a question from the list when its wait ends, however it ends.
struct Withdraw<'a> {
    captchas: &'a Captchas,
    id: String,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        self.captchas.expire(&self.id);
        self.captchas.solving.lock().unwrap().remove(&self.id);
        self.captchas.events.changed(Topic::Captchas);
    }
}

impl Captchas {
    pub fn new(events: Events) -> Self {
        let solver = crate::solver::Solver::new(events.clone());
        Self::with_solver(events, std::sync::Arc::new(solver))
    }

    pub fn with_solver(events: Events, solver: std::sync::Arc<crate::solver::Solver>) -> Self {
        Self {
            pending: Mutex::default(),
            ended: Mutex::default(),
            solving: Mutex::default(),
            events,
            solver,
            on_waiting: OnceLock::new(),
        }
    }

    /// Calls `f` for every captcha that waits for the person: not for one the solving service
    /// answers, and not for passwords.
    pub fn on_waiting(&self, f: impl Fn(Waiting) + Send + Sync + 'static) {
        let _ = self.on_waiting.set(Box::new(f));
    }

    /// Waits until the user solved the captcha, cancelled it or `TIMEOUT` passed.
    #[cfg(test)]
    pub async fn request(&self, asker: &Asker, req: CaptchaRequest) -> Result<String, String> {
        self.request_answer(asker, req).await.map(|a| a.token)
    }

    /// The solving service's answer if it has one, else the person's, who has `TIMEOUT`.
    pub async fn request_answer(
        &self,
        asker: &Asker,
        req: CaptchaRequest,
    ) -> Result<Answer, String> {
        let kind = req.kind.to_lowercase();
        if !["recaptcha", "hcaptcha", "turnstile", "image", "grid"].contains(&kind.as_str()) {
            return Err(format!("unknown captcha kind {kind}"));
        }
        let url = url::Url::parse(&req.page_url).map_err(|e| format!("page url: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("captcha needs an http(s) page".into());
        }
        if kind == "image" {
            if !req
                .image
                .as_deref()
                .is_some_and(|i| i.starts_with("data:image/"))
            {
                return Err("image captcha without a picture".into());
            }
        } else if kind == "grid" {
            let example = req
                .image
                .as_deref()
                .is_some_and(|i| i.starts_with("data:image/"));
            let pictures = !req.images.is_empty()
                && req.images.len() <= MAX_GRID_IMAGES
                && req.images.iter().all(|i| i.starts_with("data:image/"));
            if !example || !pictures {
                return Err("grid captcha without its pictures".into());
            }
        } else if req.site_key.trim().is_empty() {
            return Err("captcha needs a site key".into());
        }
        let now = now_ms();
        let for_solver = (kind != "grid").then(|| req.clone());
        let mut view = CaptchaView {
            id: crate::crypto::random_token()[..16].to_string(),
            secret: crate::crypto::random_token(),
            plugin_id: asker.plugin_id.clone(),
            plugin_name: asker.plugin_name.clone(),
            kind,
            site_key: req.site_key.trim().to_string(),
            page_url: req.page_url.clone(),
            host: url.host_str().unwrap_or_default().to_string(),
            enterprise: req.enterprise,
            image: req.image,
            images: req.images,
            columns: req.columns.filter(|c| (1..=12).contains(c)),
            link: asker.link.clone(),
            name: None,
            wrong: false,
            solver: false,
            created_at: now,
            expires_at: now + TIMEOUT.as_millis() as i64,
        };
        if let Some(req) = for_solver {
            if let Some(answer) = self.ask_solver(asker, &req, &view).await {
                return Ok(answer);
            }
            let now = now_ms();
            view.created_at = now;
            view.expires_at = now + TIMEOUT.as_millis() as i64;
        }
        if let Some(tell) = self.on_waiting.get() {
            tell(Waiting {
                kind: view.kind.clone(),
                host: view.host.clone(),
                plugin_id: view.plugin_id.clone(),
                link: view.link.clone(),
                expires_at: view.expires_at,
            });
        }
        let _asking = asker.holds.asking(true);
        self.wait(&asker.plugin_id, view).await.map(|token| Answer {
            token,
            user_agent: None,
        })
    }

    /// The solving service's answer; `None`: not set up for this kind, or it failed. The UI
    /// shows the captcha as being solved meanwhile.
    async fn ask_solver(
        &self,
        asker: &Asker,
        req: &CaptchaRequest,
        view: &CaptchaView,
    ) -> Option<Answer> {
        let tries = crate::solver::tries_key(&asker.plugin_id, asker.link.as_deref());
        let shown = CaptchaView {
            solver: true,
            secret: String::new(),
            image: None,
            ..view.clone()
        };
        self.solving.lock().unwrap().insert(view.id.clone(), shown);
        self.events.changed(Topic::Captchas);
        let _guard = Withdraw {
            captchas: self,
            id: view.id.clone(),
        };
        let solved = self.solver.solve(&tries, req, &view.kind).await?;
        Some(Answer {
            token: solved.token,
            user_agent: solved.user_agent,
        })
    }

    /// The download password for the asker's link, like JD's `getUserInput("Password?")`.
    /// `wrong`: the last one was rejected by the hoster.
    pub async fn ask_password(&self, asker: &Asker, wrong: bool) -> Result<String, String> {
        let link = asker.link.clone().unwrap_or_default();
        let host = url::Url::parse(&link)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let now = now_ms();
        let view = CaptchaView {
            id: crate::crypto::random_token()[..16].to_string(),
            secret: crate::crypto::random_token(),
            plugin_id: asker.plugin_id.clone(),
            plugin_name: asker.plugin_name.clone(),
            kind: "password".into(),
            site_key: String::new(),
            page_url: link,
            host,
            enterprise: false,
            image: None,
            images: Vec::new(),
            columns: None,
            link: asker.link.clone(),
            name: asker.name.clone(),
            wrong,
            solver: false,
            created_at: now,
            expires_at: now + TIMEOUT.as_millis() as i64,
        };
        let _asking = asker.holds.asking(false);
        self.wait(&asker.plugin_id, view).await
    }

    /// The password of an archive none of the known passwords opens, like JD's
    /// ExtractPasswordDialog (ExtractionListenerList, `PASSWORD_NEEDED_TO_CONTINUE`).
    /// `package`: shown next to the archive; `wrong`: the last answer did not open it.
    pub async fn ask_archive_password(
        &self,
        archive: &str,
        package: Option<&str>,
        wrong: bool,
    ) -> Result<String, String> {
        let now = now_ms();
        let view = CaptchaView {
            id: crate::crypto::random_token()[..16].to_string(),
            secret: crate::crypto::random_token(),
            plugin_id: "extract".into(),
            plugin_name: package.unwrap_or_default().to_string(),
            kind: ARCHIVE_PASSWORD.into(),
            site_key: String::new(),
            page_url: String::new(),
            host: String::new(),
            enterprise: false,
            image: None,
            images: Vec::new(),
            columns: None,
            link: None,
            name: Some(archive.to_string()),
            wrong,
            solver: false,
            created_at: now,
            expires_at: now + TIMEOUT.as_millis() as i64,
        };
        self.wait("extract", view).await
    }

    async fn wait(&self, plugin: &str, view: CaptchaView) -> Result<String, String> {
        let id = view.id.clone();
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(id.clone(), Pending { view, tx });
        tracing::info!(%plugin, %id, "waiting for the user");
        self.events.changed(Topic::Captchas);
        // The caller's future is often dropped while it waits here (the download was paused or
        // deleted, the plugin call ran out of time): the question goes away with it.
        let _guard = Withdraw { captchas: self, id };
        match tokio::time::timeout(TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("cancelled".into()),
            Err(_) => Err("timeout".into()),
        }
    }

    /// The questions waiting for the person, and the captchas at the solving service
    /// (`solver: true`, without their secret).
    pub fn list(&self) -> Vec<CaptchaView> {
        let mut v: Vec<_> = self
            .pending
            .lock()
            .unwrap()
            .values()
            .map(|p| p.view.clone())
            .collect();
        v.extend(self.solving.lock().unwrap().values().cloned());
        v.sort_by_key(|c| c.created_at);
        v
    }

    /// Takes a question off the list that nobody answered.
    fn expire(&self, id: &str) -> Option<Pending> {
        let mut pending = self.pending.lock().unwrap();
        let p = pending.remove(id)?;
        self.ended
            .lock()
            .unwrap()
            .add(id, &p.view.secret, Refused::Expired);
        Some(p)
    }

    #[cfg(test)]
    pub fn solve(&self, id: &str, secret: &str, token: &str) -> bool {
        self.answer(id, secret, token).is_ok()
    }

    /// The person's answer, from the browser extension, the userscript or the UI.
    pub fn answer(&self, id: &str, secret: &str, token: &str) -> Result<(), Refused> {
        let mut pending = self.pending.lock().unwrap();
        let Some(p) = pending
            .get(id)
            .filter(|p| same(p.view.secret.as_bytes(), secret.as_bytes()))
        else {
            return Err(self.ended.lock().unwrap().why(id, secret));
        };
        // A password is taken as typed; a token never has spaces around it.
        let answer = if p.view.kind == "password" || p.view.kind == ARCHIVE_PASSWORD {
            token
        } else {
            token.trim()
        };
        if answer.is_empty()
            || (p.view.kind == "grid" && !grid_answer_fits(answer, p.view.images.len()))
        {
            return Err(Refused::Invalid);
        }
        let answer = answer.to_string();
        let p = pending.remove(id).unwrap();
        self.ended.lock().unwrap().add(id, secret, Refused::Solved);
        let _ = p.tx.send(Ok(answer));
        Ok(())
    }

    pub fn cancel(&self, id: &str) -> bool {
        match self.expire(id) {
            Some(p) => {
                let _ = p.tx.send(Err("cancelled".into()));
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn asker(c: &Arc<Captchas>) -> Asker {
        Asker {
            captchas: c.clone(),
            plugin_id: "fk".into(),
            plugin_name: "Filekeeper".into(),
            link: Some("https://filekeeper.net/abc".into()),
            name: Some("file.rar".into()),
            password: None,
            holds: Default::default(),
        }
    }

    fn req() -> CaptchaRequest {
        CaptchaRequest {
            kind: "reCaptcha".into(),
            site_key: "6Lkey".into(),
            page_url: "https://filekeeper.net/abc".into(),
            enterprise: false,
            image_url: None,
            image_urls: Vec::new(),
            columns: None,
            headers: Default::default(),
            image: None,
            images: Vec::new(),
        }
    }

    #[tokio::test]
    async fn solved_with_the_secret_only() {
        let c = Arc::new(Captchas::new(Events::new()));
        let wait = tokio::spawn({
            let c = c.clone();
            async move { c.request(&asker(&c), req()).await }
        });
        let view = loop {
            if let Some(v) = c.list().pop() {
                break v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(
            (view.kind.as_str(), view.host.as_str()),
            ("recaptcha", "filekeeper.net")
        );
        assert!(!c.solve(&view.id, "wrong", "TOKEN"));
        assert!(c.solve(&view.id, &view.secret, "TOKEN"));
        assert_eq!(wait.await.unwrap(), Ok("TOKEN".into()));
        assert!(c.list().is_empty());
    }

    #[test]
    fn grid_answers_are_positions_inside_the_grid() {
        assert!(grid_answer_fits("1", 12));
        assert!(grid_answer_fits("12,3,7", 12));
        for bad in ["", "0", "13", "1,1", "1,", ",1", "a", "1 2", "-1"] {
            assert!(!grid_answer_fits(bad, 12), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn grid_needs_its_pictures() {
        let c = Arc::new(Captchas::new(Events::new()));
        let png = "data:image/png;base64,iVBORw==".to_string();
        let grid = |image: Option<String>, images: Vec<String>| CaptchaRequest {
            kind: "grid".into(),
            image,
            images,
            ..req()
        };
        assert!(c
            .request(&asker(&c), grid(None, vec![png.clone()]))
            .await
            .is_err());
        assert!(c
            .request(&asker(&c), grid(Some(png.clone()), vec![]))
            .await
            .is_err());
        let many = vec![png.clone(); MAX_GRID_IMAGES + 1];
        assert!(c
            .request(&asker(&c), grid(Some(png.clone()), many))
            .await
            .is_err());
        let not_an_image = vec!["https://evil.example/x.png".to_string()];
        assert!(c
            .request(&asker(&c), grid(Some(png), not_an_image))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn cancelled_and_rejected() {
        let c = Arc::new(Captchas::new(Events::new()));
        let bad = CaptchaRequest {
            kind: "image".into(),
            ..req()
        };
        assert!(c.request(&asker(&c), bad).await.is_err());
        let wait = tokio::spawn({
            let c = c.clone();
            async move { c.request(&asker(&c), req()).await }
        });
        while c.list().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(c.cancel(&c.list()[0].id));
        assert_eq!(wait.await.unwrap(), Err("cancelled".into()));
    }

    #[tokio::test]
    async fn dropped_wait_withdraws_the_question() {
        let c = Arc::new(Captchas::new(Events::new()));
        let wait = tokio::spawn({
            let c = c.clone();
            async move { c.request(&asker(&c), req()).await }
        });
        while c.list().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Like a paused download: the plugin call is dropped while it waits.
        wait.abort();
        let _ = wait.await;
        assert!(c.list().is_empty());
    }

    #[tokio::test]
    async fn password_taken_as_typed() {
        let c = Arc::new(Captchas::new(Events::new()));
        let wait = tokio::spawn({
            let c = c.clone();
            async move { c.ask_password(&asker(&c), true).await }
        });
        let view = loop {
            if let Some(v) = c.list().pop() {
                break v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(view.kind, "password");
        assert_eq!(view.name.as_deref(), Some("file.rar"));
        assert!(view.wrong);
        assert!(!c.solve(&view.id, &view.secret, ""));
        assert!(c.solve(&view.id, &view.secret, " pw "));
        assert_eq!(wait.await.unwrap(), Ok(" pw ".into()));
    }

    #[tokio::test]
    async fn archive_password_taken_as_typed() {
        let c = Arc::new(Captchas::new(Events::new()));
        let wait = tokio::spawn({
            let c = c.clone();
            async move {
                c.ask_archive_password("x.part1.rar", Some("X"), false)
                    .await
            }
        });
        let view = loop {
            if let Some(v) = c.list().pop() {
                break v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(
            (
                view.kind.as_str(),
                view.name.as_deref(),
                view.plugin_name.as_str()
            ),
            (ARCHIVE_PASSWORD, Some("x.part1.rar"), "X")
        );
        assert!(!view.wrong);
        assert!(c.solve(&view.id, &view.secret, " pw "));
        assert_eq!(wait.await.unwrap(), Ok(" pw ".into()));
    }

    #[test]
    fn password_slot_reports_changes_only() {
        let p = Password::new(Some("a".into()));
        p.set(Some("a".into()));
        assert_eq!(p.changed(), None);
        p.set(None);
        assert_eq!(p.changed(), Some(None));
        p.set(Some("b".into()));
        assert_eq!(
            (p.get(), p.changed()),
            (Some("b".into()), Some(Some("b".into())))
        );
    }
}
