//! "Connect extension": instead of a token that is copied by hand, Haul hands the browser
//! extension a one-time code. The logged-in user asks for it, Haul's page passes it on, and once
//! the user has confirmed the address in the extension's own page, the extension exchanges it here
//! for an API token of its own (listed and removed with the others, `api_tokens.rs`).
//!
//! The code lives a few minutes, works once, dies with the session that asked for it and is kept
//! as a hash in memory only: a restart forgets it.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};

use crate::api::{ApiError, ApiResult, App};
use crate::auth::{self, Login, Person};
use crate::crypto::{random_token, sha256_hex};
use crate::events::Topic;
use crate::login_limit::LoginLimiter;
use crate::util::now_ms;

const CODE_MS: i64 = 5 * 60_000;
/// Codes waiting at once; the oldest goes when another is asked for.
const MAX_CODES: usize = 8;
/// What the name of a token starts with, in the language of the one who clicked.
const MAX_LABEL: usize = 40;
const MAX_BROWSER: usize = 50;

struct Pending {
    hash: String,
    expires_at: i64,
    label: String,
    /// Hash of the session that asked; none with the login of a reverse proxy.
    session: Option<String>,
}

#[derive(Default)]
pub struct Codes {
    pending: Mutex<Vec<Pending>>,
    /// Wrong codes; its own, so that they never lock the sign-in.
    limiter: LoginLimiter,
}

impl Codes {
    fn issue(&self, label: String, session: Option<String>, now: i64) -> String {
        let code = random_token();
        let mut pending = self.pending.lock().unwrap();
        pending.retain(|p| p.expires_at > now);
        if pending.len() >= MAX_CODES {
            pending.remove(0);
        }
        pending.push(Pending {
            hash: sha256_hex(&code),
            expires_at: now + CODE_MS,
            label,
            session,
        });
        code
    }

    /// The code's request, which is gone with that: a code works once.
    fn take(&self, code: &str, now: i64) -> Option<Pending> {
        let hash = sha256_hex(code);
        let mut pending = self.pending.lock().unwrap();
        let at = pending.iter().position(|p| p.hash == hash)?;
        Some(pending.remove(at)).filter(|p| p.expires_at > now)
    }
}

/// Only for the logged-in user.
pub fn protected_routes() -> Router<Arc<App>> {
    Router::new().route("/extension/codes", post(create))
}

/// Without login: the code is the proof.
pub fn public_routes() -> Router<Arc<App>> {
    Router::new().route("/extension/connect", post(connect))
}

#[derive(Deserialize)]
struct CodeInput {
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Code {
    code: String,
    expires_in: i64,
}

async fn create(
    State(app): State<Arc<App>>,
    _: Person,
    Extension(login): Extension<Login>,
    Json(input): Json<CodeInput>,
) -> ApiResult<Json<Code>> {
    let label = input.name.trim().to_string();
    if label.is_empty() || label.chars().count() > MAX_LABEL {
        let message = crate::msg!("server_token_nameInvalid", max = MAX_LABEL);
        return Err(ApiError::bad_request(message));
    }
    let session = match login {
        Login::Session(token) => Some(sha256_hex(&token)),
        Login::Proxy | Login::Token(_) => None,
    };
    let code = app.pairing.issue(label, session, now_ms());
    Ok(Json(Code {
        code,
        expires_in: CODE_MS / 1000,
    }))
}

#[derive(Deserialize)]
struct ConnectInput {
    /// E.g. `Brave, Linux`.
    browser: String,
}

#[derive(Serialize)]
struct Connected {
    token: String,
}

/// The code comes as `Authorization: Bearer`, as a token does: what a reverse proxy lets past its
/// single sign-on for the extension lets this through too.
async fn connect(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(input): Json<ConnectInput>,
) -> ApiResult<Json<Connected>> {
    if let Some(wait) = app.pairing.limiter.locked_for() {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            crate::msg!("server_pairing_tooManyAttempts", seconds = wait),
        ));
    }
    let code = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let Some(pending) = app.pairing.take(code.trim(), now_ms()) else {
        app.pairing.limiter.record_failure();
        return Err(invalid());
    };
    if let Some(session) = &pending.session {
        if !auth::session_alive(&app, session).await {
            return Err(invalid());
        }
    }
    let token = random_token();
    let name = format!("{}, {}", pending.label, browser_name(&input.browser));
    add_token(&app, &name, &token).await?;
    app.engine.events.changed(Topic::Settings);
    Ok(Json(Connected { token }))
}

fn invalid() -> ApiError {
    let message = crate::msg!("server_pairing_codeInvalid");
    ApiError::new(StatusCode::FORBIDDEN, message)
}

/// What the extension calls its browser, fit for a name in the list.
fn browser_name(given: &str) -> String {
    let clean: String = given
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_BROWSER)
        .collect();
    match clean.trim() {
        "" => "Browser".to_string(),
        name => name.to_string(),
    }
}

/// A new token of its own: a second browser of the same kind gets `… 2`, never the first one's.
async fn add_token(app: &App, name: &str, token: &str) -> ApiResult<()> {
    for n in 1..=100 {
        let name = match n {
            1 => name.to_string(),
            n => format!("{name} {n}"),
        };
        let added = sqlx::query(
            "INSERT INTO api_tokens(name, token_hash, created_at) VALUES(?, ?, ?)
             ON CONFLICT(name) DO NOTHING",
        )
        .bind(name)
        .bind(sha256_hex(token))
        .bind(now_ms())
        .execute(&app.engine.db)
        .await?;
        if added.rows_affected() == 1 {
            return Ok(());
        }
    }
    let message = crate::msg!("server_token_nameTaken");
    Err(ApiError::new(StatusCode::CONFLICT, message))
}

#[cfg(test)]
mod tests;
