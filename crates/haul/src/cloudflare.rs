//! Cloudflare's browser check ("Just a moment…") through a solver: FlareSolverr or Byparr, which
//! speak the same API (`POST /v1` with `request.get`). They open the page in a real browser,
//! wait until Cloudflare lets it through and return the page, the cookies (`cf_clearance`) and
//! the browser's User-Agent. Cloudflare binds `cf_clearance` to that User-Agent (and the IP, so
//! the solver must run on the same connection as Haul), so every later request to that site,
//! the download included, goes out with it.
//!
//! The solver only helps with the automatic check. A Turnstile or reCaptcha a person has to
//! click stays with the userscript (`captcha.rs`).

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::Deserialize;

use crate::plugins::host::hide_address;

/// How long the solver may take for one page; a check usually passes in 5–20 seconds.
const SOLVE_TIMEOUT: Duration = Duration::from_secs(90);

/// The solver's address in use: the setting, else `HAUL_CF_SOLVER`. `None`: no solver.
static SOLVER: RwLock<Option<String>> = RwLock::new(None);

/// The User-Agent each site was cleared with, by the domain of its `cf_clearance` cookie.
static AGENTS: LazyLock<RwLock<HashMap<String, String>>> = LazyLock::new(Default::default);

/// The solver endpoint for an address as the user typed it: `http://byparr:8191` gets `/v1`.
pub fn endpoint(address: &str) -> Option<String> {
    let a = address.trim().trim_end_matches('/');
    if a.is_empty() {
        return None;
    }
    let a = if a.contains("://") {
        a.to_string()
    } else {
        format!("http://{a}")
    };
    let path_start = a.find("://").map(|i| i + 3).unwrap_or(0);
    Some(if a[path_start..].contains('/') {
        a
    } else {
        format!("{a}/v1")
    })
}

/// Sets the solver from the setting (`setting`) or, when that is empty, from the environment.
pub fn configure(setting: &str, env: Option<&str>) {
    let address = endpoint(setting).or_else(|| env.and_then(endpoint));
    *SOLVER.write().unwrap() = address;
}

pub fn solver() -> Option<String> {
    #[cfg(test)]
    if let Some(own) = TEST_SOLVER.with(|s| s.borrow().clone()) {
        return own;
    }
    SOLVER.read().unwrap().clone()
}

#[cfg(test)]
thread_local! {
    /// A solver for the tests of one thread only: every engine a test builds resets the shared
    /// one from its settings, so a test that needs a solver can not rely on it.
    static TEST_SOLVER: std::cell::RefCell<Option<Option<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// Sets (or with `None` clears) the solver this thread's test sees, whatever other tests set.
#[cfg(test)]
pub fn set_test_solver(address: Option<&str>) {
    TEST_SOLVER.with(|s| *s.borrow_mut() = address.map(endpoint));
}

/// A Cloudflare challenge instead of the page: 403/503 with `cf-mitigated: challenge` or the
/// interstitial's markers.
pub fn is_challenge(status: u16, headers: &HashMap<String, String>, body: &str) -> bool {
    if status != 403 && status != 503 {
        return false;
    }
    headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("cf-mitigated") && v.eq_ignore_ascii_case("challenge"))
        || body.contains("<title>Just a moment...</title>")
        || body.contains("/cdn-cgi/challenge-platform/")
}

/// The User-Agent a solver cleared this URL's site with, if any.
pub fn user_agent_for(url: &str) -> Option<String> {
    let host = reqwest::Url::parse(url)
        .ok()?
        .host_str()?
        .to_ascii_lowercase();
    let agents = AGENTS.read().unwrap();
    agents
        .iter()
        .find(|(domain, _)| host == **domain || host.ends_with(&format!(".{domain}")))
        .map(|(_, ua)| ua.clone())
}

#[derive(Debug, Deserialize)]
struct SolverAnswer {
    status: String,
    #[serde(default)]
    message: String,
    solution: Option<Solution>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Solution {
    pub url: String,
    pub status: u16,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub response: String,
    #[serde(default)]
    pub cookies: Vec<SolvedCookie>,
    #[serde(default)]
    pub user_agent: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SolvedCookie {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    /// Unix seconds; missing or negative for a session cookie.
    #[serde(default)]
    pub expires: Option<f64>,
}

impl SolvedCookie {
    /// As a `Set-Cookie` value, for the cookie jar.
    pub fn set_cookie(&self) -> String {
        let mut c = format!("{}={}", self.name, self.value);
        if !self.domain.is_empty() {
            c.push_str(&format!("; Domain={}", self.domain));
        }
        c.push_str(&format!(
            "; Path={}",
            if self.path.is_empty() {
                "/"
            } else {
                &self.path
            }
        ));
        if let Some(e) = self.expires.filter(|e| *e > 0.0) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or_default();
            let left = e - now;
            c.push_str(&format!("; Max-Age={}", left.max(0.0) as i64));
        }
        if self.secure {
            c.push_str("; Secure");
        }
        if self.http_only {
            c.push_str("; HttpOnly");
        }
        c
    }
}

/// `https://host` of an address.
pub(crate) fn site_of(url: &str) -> String {
    match reqwest::Url::parse(url).map(|u| u.origin()) {
        Ok(origin) if origin.is_tuple() => origin.ascii_serialization(),
        _ => "…".into(),
    }
}

/// `text` with only the site of every address in it. `known` can hold a space, where an address
/// in a text otherwise ends.
pub(crate) fn only_sites(text: &str, known: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
        let start = rest[..at].trim_end_matches(scheme).len();
        let from = match rest[start..].starts_with(known) {
            true => start + known.len(),
            false => at,
        };
        let ends = |c: char| c.is_whitespace() || "\"<>".contains(c);
        let end = rest[from..].find(ends).map_or(rest.len(), |n| from + n);
        out.push_str(&rest[..start]);
        out.push_str(&site_of(&rest[start..end]));
        rest = &rest[end..];
    }
    out + rest
}

/// Has the solver open `url` and pass the check. `cookies` (`a=1; b=2`) go along, so the page
/// sees the session the plugin has. Remembers the User-Agent for the cleared site.
pub async fn solve(client: &Client, solver: &str, url: &str, cookies: &str) -> Result<Solution> {
    let cookies: Vec<_> = cookies
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .map(|(n, v)| serde_json::json!({ "name": n, "value": v }))
        .collect();
    let body = serde_json::json!({
        "cmd": "request.get",
        "url": url,
        "maxTimeout": (SOLVE_TIMEOUT.as_millis() - 5_000) as u64,
        "cookies": cookies,
    });
    let answer: SolverAnswer = client
        .post(solver)
        .timeout(SOLVE_TIMEOUT)
        .json(&body)
        .send()
        .await
        .map_err(hide_address)
        .context("Cloudflare solver not reachable")?
        .json()
        .await
        .map_err(hide_address)
        .context("Cloudflare solver: unexpected answer")?;
    let solution = match (answer.status.as_str(), answer.solution) {
        ("ok", Some(s)) => s,
        // Its browser's errors name the page's address, which can hold a password or key.
        (_, _) => {
            let message = only_sites(&answer.message, url);
            return Err(anyhow!("Cloudflare solver: {message}"));
        }
    };
    if !solution.user_agent.is_empty() {
        let host = reqwest::Url::parse(&solution.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase));
        let domain = solution
            .cookies
            .iter()
            .find(|c| c.name == "cf_clearance" && !c.domain.is_empty())
            .map(|c| c.domain.trim_start_matches('.').to_ascii_lowercase())
            .or(host);
        if let Some(domain) = domain {
            AGENTS
                .write()
                .unwrap()
                .insert(domain, solution.user_agent.clone());
        }
    }
    Ok(solution)
}

/// The solver's own words from a health answer, or `None` when the JSON is not one of a
/// FlareSolverr/Byparr-like service: the test button must not turn arbitrary internal JSON
/// endpoints into an oracle.
fn solver_message(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let known = ["msg", "message", "version"]
        .iter()
        .any(|k| obj.get(*k).is_some_and(serde_json::Value::is_string))
        || obj
            .get("status")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "ok" | "ready" | "error"));
    if !known {
        return None;
    }
    Some(
        obj.get("msg")
            .or_else(|| obj.get("message"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// Whether the solver at `address` answers: for the **Test** button in the settings. The
/// solver's own words when it has some (Byparr: `/health`, FlareSolverr: its root page), else "".
/// Only plain http(s) addresses without credentials, and only answers that look like a solver.
pub async fn test(client: &Client, address: &str) -> Result<String> {
    let solver = endpoint(address).ok_or_else(|| anyhow!("no address"))?;
    let parsed = reqwest::Url::parse(&solver).map_err(|_| anyhow!("invalid solver address"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        anyhow::bail!("the solver address must be http(s) and must not contain credentials");
    }
    let root = solver.trim_end_matches("/v1").to_string();
    let mut answered = None;
    for path in ["/health", "/"] {
        let resp = match client
            .get(format!("{root}{path}"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) if e.is_timeout() => return Err(anyhow!("no answer within 10 seconds")),
            Err(e) if e.is_connect() => return Err(anyhow!("connection refused or host unknown")),
            Err(e) => return Err(anyhow!("{e}")),
        };
        let status = resp.status();
        if !status.is_success() {
            answered.get_or_insert(status.as_u16());
            continue;
        }
        let text = resp.text().await.unwrap_or_default();
        if let Some(msg) = solver_message(&text) {
            return Ok(msg);
        }
        answered.get_or_insert(status.as_u16());
    }
    Err(anyhow!(
        "no Cloudflare solver answered (HTTP {})",
        answered.unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints() {
        assert_eq!(
            endpoint("byparr:8191").as_deref(),
            Some("http://byparr:8191/v1")
        );
        assert_eq!(
            endpoint(" http://flaresolverr:8191/ ").as_deref(),
            Some("http://flaresolverr:8191/v1")
        );
        assert_eq!(
            endpoint("http://host:8191/v1").as_deref(),
            Some("http://host:8191/v1")
        );
        assert_eq!(endpoint("  ").as_deref(), None);
    }

    #[test]
    fn challenges() {
        let none = HashMap::new();
        let mitigated = HashMap::from([("cf-mitigated".to_string(), "challenge".to_string())]);
        assert!(is_challenge(403, &mitigated, ""));
        assert!(is_challenge(503, &none, "<title>Just a moment...</title>"));
        assert!(!is_challenge(
            200,
            &mitigated,
            "<title>Just a moment...</title>"
        ));
        assert!(!is_challenge(403, &none, "<h1>Forbidden</h1>"));
    }

    #[test]
    fn only_solver_like_answers_count() {
        assert_eq!(
            solver_message(r#"{"msg":"FlareSolverr is ready!","version":"1.0"}"#).as_deref(),
            Some("FlareSolverr is ready!")
        );
        assert_eq!(solver_message(r#"{"status":"ok"}"#).as_deref(), Some(""));
        assert_eq!(
            solver_message(r#"{"message":"ready"}"#).as_deref(),
            Some("ready")
        );
        assert_eq!(solver_message("<html>router</html>"), None);
        assert_eq!(solver_message(r#"{"other":"value"}"#), None);
    }

    #[test]
    fn cookies_for_the_jar() {
        let c = SolvedCookie {
            name: "cf_clearance".into(),
            value: "abc".into(),
            domain: ".megaup.net".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: None,
        };
        assert_eq!(
            c.set_cookie(),
            "cf_clearance=abc; Domain=.megaup.net; Path=/; Secure; HttpOnly"
        );
    }
}
