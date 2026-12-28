use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use serde::{Deserialize, Serialize};

mod confirm;
mod forward;
mod hashing;
mod live;
mod setup;

pub use confirm::{confirm, Person};
pub use forward::ForwardAuth;
use hashing::hash_off_thread;
pub use hashing::hash_permit;
pub use live::{session_alive, Login};
pub use setup::{setup, SetupCode};

use crate::api::{ApiError, ApiResult, App};
use crate::crypto::{
    constant_time_eq, hash_password, is_token, random_token, sha256_hex, verify_password,
};
use crate::db;
use crate::events::Topic;
use crate::util::now_ms;

pub const SESSION_COOKIE: &str = "haul_session";
/// Since its last use; see `renewed`.
const SESSION_DAYS: i64 = 30;
const SESSION_MS: i64 = SESSION_DAYS * 86_400_000;
/// Slows down wrong credentials (and hides the time Argon2 took); short in tests.
const WRONG_LOGIN_DELAY: Duration = if cfg!(test) {
    Duration::from_millis(5)
} else {
    Duration::from_millis(700)
};

/// The user of `HAUL_USER`/`HAUL_PASSWORD`; without them, the code to create one in the web UI.
pub async fn ensure_initial_user(app: &App) -> anyhow::Result<()> {
    if let Some((user, pass)) = &app.engine.cfg.initial_user {
        if db::get_setting(&app.engine.db, "auth.user")
            .await?
            .is_none()
        {
            db::set_setting(&app.engine.db, "auth.user", user).await?;
            db::set_setting(&app.engine.db, "auth.password", &hash_password(pass)?).await?;
            tracing::info!("created user {user} from HAUL_USER/HAUL_PASSWORD");
        }
    }
    setup::announce_code(app).await
}

async fn session_valid(app: &App, token: &str) -> bool {
    session_end(app, token).await.is_some()
}

/// When a valid session ends, in ms.
async fn session_end(app: &App, token: &str) -> Option<i64> {
    sqlx::query_scalar("SELECT expires_at FROM sessions WHERE token_hash = ? AND expires_at > ?")
        .bind(sha256_hex(token))
        .bind(now_ms())
        .fetch_optional(&app.engine.db)
        .await
        .ok()
        .flatten()
}

/// The cookie again with the full time, once less than half of it is left: who uses Haul stays
/// logged in. None if the session ended meanwhile (logout, new password).
async fn renewed(app: &App, headers: &HeaderMap, token: &str, end: i64) -> Option<Cookie<'static>> {
    let now = now_ms();
    if end - now >= SESSION_MS / 2 {
        return None;
    }
    let renewed = sqlx::query("UPDATE sessions SET expires_at = ? WHERE token_hash = ?")
        .bind(now + SESSION_MS)
        .bind(sha256_hex(token))
        .execute(&app.engine.db)
        .await;
    let there = renewed.is_ok_and(|r| r.rows_affected() == 1);
    there.then(|| cookie(token.to_string(), cookie_secure(app, headers)))
}

fn cookie(token: String, secure: bool) -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE, token))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(secure)
        .max_age(time_days(SESSION_DAYS))
        .build()
}

pub async fn token_valid(app: &App, token: &str) -> bool {
    match db::get_setting(&app.engine.db, "auth.api_token").await {
        Ok(Some(hash)) if constant_time_eq(hash.as_bytes(), sha256_hex(token).as_bytes()) => true,
        _ => crate::api_tokens::valid(&app.engine.db, token).await,
    }
}

/// The token or code of `Authorization: Bearer`.
pub fn bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    Some(value.strip_prefix("Bearer ")?.trim().to_string())
}

/// Accepts a session cookie (browser), `Authorization: Bearer <api token>` (haul-cnl, scripts) or
/// the user a trusted reverse proxy has logged in (`auth/forward.rs`).
pub async fn require_auth(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    mut req: Request,
    next: Next,
) -> Response {
    let bearer = bearer(req.headers());
    // A token of Haul's decides alone: a removed one must not go on working through a login the
    // browser holds too. Another `Authorization`, such as a reverse proxy adds, is not looked at.
    let named = bearer.as_deref().is_some_and(is_token);
    if let Some(c) = jar.get(SESSION_COOKIE).filter(|_| !named) {
        if let Some(end) = session_end(&app, c.value()).await {
            let renewed = renewed(&app, req.headers(), c.value(), end).await;
            req.extensions_mut()
                .insert(Login::Session(c.value().into()));
            let resp = next.run(req).await;
            return match renewed {
                Some(cookie) => (CookieJar::new().add(cookie), resp).into_response(),
                None => resp,
            };
        }
    }
    if let Some(token) = bearer {
        if token_valid(&app, &token).await {
            req.extensions_mut().insert(Login::Token(token));
            return next.run(req).await;
        }
    }
    if !named && forward::proxy_user(&app, req.headers(), req.extensions()).is_some() {
        if forward::from_own_page(&req) {
            req.extensions_mut().insert(Login::Proxy);
            return next.run(req).await;
        }
        let message = crate::msg!("server_auth_otherWebsite");
        return ApiError::new(StatusCode::FORBIDDEN, message).into_response();
    }
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        crate::msg!("server_auth_notLoggedIn"),
    )
    .into_response()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthState {
    setup_required: bool,
    /// Desktop mode: no login to create, the window logs in by itself.
    desktop: bool,
    logged_in: bool,
    /// Logged in by the reverse proxy: no logout and no password in Haul.
    proxy: bool,
    user: Option<String>,
}

pub async fn state(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    req: Request,
) -> ApiResult<Json<AuthState>> {
    if let Some(user) = forward::proxy_user(&app, req.headers(), req.extensions()) {
        return Ok(Json(AuthState {
            setup_required: false,
            desktop: false,
            logged_in: true,
            proxy: true,
            user: Some(user),
        }));
    }
    let user = db::get_setting(&app.engine.db, "auth.user").await?;
    let logged_in = match jar.get(SESSION_COOKIE) {
        Some(c) => session_valid(&app, c.value()).await,
        None => false,
    };
    let desktop = app.engine.cfg.desktop_token.is_some();
    Ok(Json(AuthState {
        setup_required: user.is_none() && !desktop,
        desktop,
        logged_in,
        proxy: false,
        user: logged_in.then_some(user).flatten(),
    }))
}

#[derive(Deserialize)]
pub struct Credentials {
    user: String,
    password: String,
}

/// Whether a TLS-terminating proxy in front of Haul says the request was HTTPS.
fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"))
}

fn cookie_secure(app: &App, headers: &HeaderMap) -> bool {
    app.engine.cfg.cookie_secure || request_is_https(headers)
}

async fn new_session(app: &App, jar: CookieJar, secure: bool) -> ApiResult<CookieJar> {
    let token = random_token();
    sqlx::query("INSERT INTO sessions(token_hash, expires_at) VALUES(?, ?)")
        .bind(sha256_hex(&token))
        .bind(now_ms() + SESSION_MS)
        .execute(&app.engine.db)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE expires_at < ?")
        .bind(now_ms())
        .execute(&app.engine.db)
        .await?;
    Ok(jar.add(cookie(token, secure)))
}

/// Checks a sign-in and counts a wrong one while it holds the permit: guesses sent all at once
/// wait for it, and those behind the lock are refused without hashing.
async fn login_ok(
    app: &Arc<App>,
    user_ok: bool,
    password: String,
    hash: Option<String>,
) -> ApiResult<bool> {
    let permit = hash_permit().await;
    if let Some(locked) = locked(app) {
        return Err(locked);
    }
    let app = app.clone();
    // All of it in the task: it runs to its end also when the client hangs up.
    let ok = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let ok = hash.is_some_and(|h| verify_password(&password, &h)) && user_ok;
        if !ok {
            app.login_limiter.record_failure();
        }
        ok
    })
    .await?;
    Ok(ok)
}

fn locked(app: &App) -> Option<ApiError> {
    app.login_limiter.locked_for().map(|wait| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            crate::msg!("server_auth_tooManyAttempts", seconds = wait),
        )
    })
}

fn time_days(days: i64) -> time::Duration {
    time::Duration::days(days)
}

pub async fn login(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> ApiResult<(CookieJar, StatusCode)> {
    if let Some(locked) = locked(&app) {
        return Err(locked);
    }
    let user = db::get_setting(&app.engine.db, "auth.user").await?;
    let hash = db::get_setting(&app.engine.db, "auth.password").await?;
    // Both checks always run, so the time taken does not tell whether the user name was right.
    let user_ok = user
        .as_deref()
        .is_some_and(|u| constant_time_eq(u.as_bytes(), c.user.trim().as_bytes()));
    if !login_ok(&app, user_ok, c.password, hash).await? {
        tokio::time::sleep(WRONG_LOGIN_DELAY).await;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            crate::msg!("server_auth_wrongCredentials"),
        ));
    }
    app.login_limiter.record_success();
    let secure = cookie_secure(&app, &headers);
    Ok((
        new_session(&app, jar, secure).await?,
        StatusCode::NO_CONTENT,
    ))
}

#[derive(Deserialize)]
pub struct DesktopToken {
    token: String,
}

/// Desktop mode: the window logs in with the token of this run, which the desktop passes in the
/// window's address and keeps in a file only this user can read. Outside it: not found.
pub async fn desktop_login(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(t): Json<DesktopToken>,
) -> ApiResult<(CookieJar, StatusCode)> {
    let Some(expected) = &app.engine.cfg.desktop_token else {
        return Err(ApiError::not_found());
    };
    // Compared as hashes in constant time: no timing that tells how much of the token was right
    let given = sha256_hex(t.token.trim());
    let wanted = sha256_hex(expected);
    if !constant_time_eq(given.as_bytes(), wanted.as_bytes()) {
        tokio::time::sleep(WRONG_LOGIN_DELAY).await;
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            crate::msg!("server_auth_desktopToken"),
        ));
    }
    let secure = cookie_secure(&app, &headers);
    Ok((
        new_session(&app, jar, secure).await?,
        StatusCode::NO_CONTENT,
    ))
}

pub async fn logout(
    State(app): State<Arc<App>>,
    jar: CookieJar,
) -> ApiResult<(CookieJar, StatusCode)> {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(sha256_hex(c.value()))
            .execute(&app.engine.db)
            .await?;
        app.engine.events.changed(Topic::Settings);
    }
    Ok((
        jar.remove(Cookie::build(SESSION_COOKIE).path("/")),
        StatusCode::NO_CONTENT,
    ))
}

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

pub async fn change_password(
    State(app): State<Arc<App>>,
    _: Person,
    Json(p): Json<PasswordChange>,
) -> ApiResult<StatusCode> {
    confirm(&app, &p.current).await?;
    if p.new.len() < 8 {
        return Err(ApiError::bad_request(crate::msg!(
            "server_auth_newPasswordTooShort"
        )));
    }
    let hash = hash_off_thread(p.new.clone()).await?;
    db::set_setting(&app.engine.db, "auth.password", &hash).await?;
    // The new password ends every session: a stolen cookie must not outlive it.
    sqlx::query("DELETE FROM sessions")
        .execute(&app.engine.db)
        .await?;
    app.engine.events.changed(Topic::Settings);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct NewToken {
    token: String,
}

/// Creates a new API token for the browser extension and haul-cnl, instead of their old one;
/// other programs have their own (`api_tokens.rs`). Only its hash is stored; the token is shown once.
/// Only for a person, as with those (`Person`).
pub async fn rotate_token(State(app): State<Arc<App>>, _: Person) -> ApiResult<Json<NewToken>> {
    let token = random_token();
    db::set_setting(&app.engine.db, "auth.api_token", &sha256_hex(&token)).await?;
    app.engine.events.changed(Topic::Settings);
    Ok(Json(NewToken { token }))
}

#[cfg(test)]
mod session_tests;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod token_tests;
