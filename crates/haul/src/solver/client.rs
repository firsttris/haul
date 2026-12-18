//! The `createTask` / `getTaskResult` protocol (Anti-Captcha's, which 2Captcha's v2 API,
//! CapSolver, CapMonster, YesCaptcha and OhMyCaptcha speak too).

use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;

/// The service is down or not reachable: no task for this time.
const UNREACHABLE_PAUSE: Duration = Duration::from_secs(5 * 60);
/// Wrong key, no money, blocked IP: no task until the settings change or this time passed.
const ACCOUNT_PAUSE: Duration = Duration::from_secs(30 * 60);

/// Codes that say the account or the service cannot work now, whatever the captcha.
const ACCOUNT_ERRORS: &[&str] = &[
    "ERROR_KEY_DOES_NOT_EXIST",
    "ERROR_WRONG_USER_KEY",
    "ERROR_KEY_DENIED_ACCESS",
    "ERROR_ZERO_BALANCE",
    "ERROR_SETTLEMENT_FAILED",
    "ERROR_IP_NOT_ALLOWED",
    "ERROR_IP_BLOCKED",
    "ERROR_IP_BANNED",
    "ERROR_ACCOUNT_SUSPENDED",
    "ERROR_KEY_TEMP_BLOCKED",
];
/// The service says it is down (CapSolver spells it `UNAVALIABLE`).
const SERVICE_ERRORS: &[&str] = &["ERROR_SERVICE_UNAVALIABLE", "ERROR_SERVICE_UNAVAILABLE"];

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The service cannot solve anything now (wrong key, no money, unreachable): the solver
    /// pauses for the given time.
    Service(String, Duration),
    /// Only this captcha failed (unsolvable, not supported, took too long).
    Task(String),
}

#[derive(Debug)]
pub struct Solved {
    pub token: String,
    /// The browser identity the service solved with; the site may want it for the token.
    pub user_agent: Option<String>,
    /// A number at most services, a UUID at CapSolver and OhMyCaptcha.
    pub task_id: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Answer {
    error_id: i64,
    error_code: Option<String>,
    error_description: Option<String>,
    task_id: Option<Value>,
    status: Option<String>,
    solution: Option<Value>,
    balance: Option<f64>,
}

impl Answer {
    fn failure(&self) -> Option<Failure> {
        if self.error_id == 0 && self.status.as_deref() != Some("failed") {
            return None;
        }
        let code = self.error_code.clone().unwrap_or_default();
        let text = match (&self.error_description, code.is_empty()) {
            (Some(d), false) if !d.is_empty() => format!("{code}: {d}"),
            (Some(d), true) => d.clone(),
            _ if !code.is_empty() => code.clone(),
            _ => format!("error {}", self.error_id),
        };
        Some(if ACCOUNT_ERRORS.contains(&code.as_str()) {
            Failure::Service(text, ACCOUNT_PAUSE)
        } else if SERVICE_ERRORS.contains(&code.as_str()) {
            Failure::Service(text, UNREACHABLE_PAUSE)
        } else {
            Failure::Task(text)
        })
    }
}

/// One request to the service. Not reachable or no JSON answer: the service is out.
async fn call(client: &Client, url: &str, body: &Value) -> Result<Answer, Failure> {
    let resp = client
        .post(url)
        .timeout(Duration::from_secs(30))
        .json(body)
        .send()
        .await
        .map_err(|e| {
            let what = if e.is_timeout() {
                "no answer within 30 seconds".to_string()
            } else if e.is_connect() {
                "connection refused or host unknown".to_string()
            } else {
                e.to_string()
            };
            Failure::Service(format!("not reachable: {what}"), UNREACHABLE_PAUSE)
        })?;
    let status = resp.status();
    // Errors come as JSON with a 4xx status at some services (CapSolver: 400, 401).
    let text = resp.text().await.unwrap_or_default();
    match serde_json::from_str::<Answer>(&text) {
        Ok(a) => Ok(a),
        Err(_) if status == reqwest::StatusCode::UNAUTHORIZED => Err(Failure::Service(
            "HTTP 401: the key was refused".into(),
            ACCOUNT_PAUSE,
        )),
        Err(_) => Err(Failure::Service(
            format!("unexpected answer (HTTP {})", status.as_u16()),
            UNREACHABLE_PAUSE,
        )),
    }
}

fn solved(kind: &str, solution: &Value, task_id: Option<Value>) -> Result<Solved, Failure> {
    let field = |k: &str| {
        solution
            .get(k)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    };
    let token = if kind == "image" {
        field("text")
    } else {
        field("gRecaptchaResponse").or_else(|| field("token"))
    };
    let token = token.ok_or_else(|| Failure::Task("the answer has no solution".into()))?;
    Ok(Solved {
        token: token.trim().to_string(),
        user_agent: field("userAgent").map(str::to_string),
        task_id,
    })
}

/// Creates the task and asks for its result every `poll` until `limit` passed.
pub async fn solve(
    client: &Client,
    base: &str,
    key: &str,
    kind: &str,
    task: Value,
    poll: Duration,
    limit: Duration,
) -> Result<Solved, Failure> {
    let until = tokio::time::Instant::now() + limit;
    let created = call(
        client,
        &format!("{base}/createTask"),
        &serde_json::json!({ "clientKey": key, "task": task }),
    )
    .await?;
    if let Some(f) = created.failure() {
        return Err(f);
    }
    // CapSolver answers image tasks right away.
    if created.status.as_deref() == Some("ready") {
        if let Some(solution) = &created.solution {
            return solved(kind, solution, created.task_id);
        }
    }
    let task_id = created
        .task_id
        .filter(|id| id.is_number() || id.as_str().is_some_and(|s| !s.is_empty()))
        .ok_or_else(|| Failure::Task("createTask gave no taskId".into()))?;
    loop {
        if tokio::time::Instant::now() + poll > until {
            return Err(Failure::Task(format!(
                "no answer within {} seconds",
                limit.as_secs()
            )));
        }
        tokio::time::sleep(poll).await;
        let body = serde_json::json!({ "clientKey": key, "taskId": task_id });
        // A lost answer while polling is not yet a dead service: ask again next round.
        let Ok(result) = call(client, &format!("{base}/getTaskResult"), &body).await else {
            continue;
        };
        if let Some(f) = result.failure() {
            return Err(f);
        }
        match (result.status.as_deref(), &result.solution) {
            (Some("ready"), Some(solution)) => return solved(kind, solution, Some(task_id)),
            (Some("ready"), None) => return Err(Failure::Task("ready without a solution".into())),
            _ => {} // processing, idle
        }
    }
}

/// The account's balance.
pub async fn balance(client: &Client, base: &str, key: &str) -> Result<f64, Failure> {
    let a = call(
        client,
        &format!("{base}/getBalance"),
        &serde_json::json!({ "clientKey": key }),
    )
    .await?;
    if let Some(f) = a.failure() {
        return Err(f);
    }
    a.balance
        .ok_or_else(|| Failure::Task("the answer has no balance".into()))
}

/// Tells the service an answer was wrong (2Captcha refunds it). Failures are only logged.
pub async fn report_incorrect(client: &Client, url: &str, key: &str, task_id: &Value) {
    let body = serde_json::json!({ "clientKey": key, "taskId": task_id });
    match call(client, url, &body).await {
        Ok(a) if a.error_id == 0 => tracing::info!(%task_id, "reported a wrong captcha answer"),
        Ok(a) => tracing::warn!(%task_id, code = ?a.error_code, "report of a wrong answer refused"),
        Err(e) => tracing::warn!(%task_id, ?e, "report of a wrong answer failed"),
    }
}
