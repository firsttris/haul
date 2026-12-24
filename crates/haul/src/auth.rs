use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use serde::{Deserialize, Serialize};

mod hashing;

use hashing::{hash_off_thread, hash_permit, verify_off_thread};

use crate::api::{ApiError, ApiResult, App};
use crate::crypto::{constant_time_eq, hash_password, random_token, sha256_hex, verify_password};
use crate::db;
use crate::util::now_ms;

pub const SESSION_COOKIE: &str = "haul_session";
const SESSION_DAYS: i64 = 30;
/// Slows down wrong credentials (and hides the time Argon2 took); short in tests.
const WRONG_LOGIN_DELAY: Duration = if cfg!(test) {
    Duration::from_millis(5)
} else {
    Duration::from_millis(700)
};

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
    Ok(())
}

async fn session_valid(app: &App, token: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM sessions WHERE token_hash = ? AND expires_at > ?")
        .bind(sha256_hex(token))
        .bind(now_ms())
        .fetch_optional(&app.engine.db)
        .await
        .ok()
        .flatten()
        .is_some()
}

pub async fn token_valid(app: &App, token: &str) -> bool {
    match db::get_setting(&app.engine.db, "auth.api_token").await {
        Ok(Some(hash)) if constant_time_eq(hash.as_bytes(), sha256_hex(token).as_bytes()) => true,
        _ => crate::api_tokens::valid(&app.engine.db, token).await,
    }
}

/// Accepts a session cookie (browser) or `Authorization: Bearer <api token>` (haul-cnl, scripts).
pub async fn require_auth(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    req: Request,
    next: Next,
) -> Response {
    if let Some(c) = jar.get(SESSION_COOKIE) {
        if session_valid(&app, c.value()).await {
            return next.run(req).await;
        }
    }
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    if let Some(token) = bearer {
        if token_valid(&app, token.trim()).await {
            return next.run(req).await;
        }
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "error": crate::msg!("server_auth_notLoggedIn") })),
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
    user: Option<String>,
}

pub async fn state(State(app): State<Arc<App>>, jar: CookieJar) -> ApiResult<Json<AuthState>> {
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
        .bind(now_ms() + SESSION_DAYS * 86_400_000)
        .execute(&app.engine.db)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE expires_at < ?")
        .bind(now_ms())
        .execute(&app.engine.db)
        .await?;
    let cookie = Cookie::build((SESSION_COOKIE, token))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(secure)
        .max_age(time_days(SESSION_DAYS))
        .build();
    Ok(jar.add(cookie))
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

/// Stores user and password together: a request that ends in between must not leave a user
/// without a password. `false` if another request created the user meanwhile.
async fn create_user(app: &App, user: &str, hash: &str) -> ApiResult<bool> {
    let mut tx = app.engine.db.begin().await?;
    let created = sqlx::query(
        "INSERT INTO settings(key, value) VALUES('auth.user', ?) ON CONFLICT(key) DO NOTHING",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if created {
        sqlx::query(
            "INSERT INTO settings(key, value) VALUES('auth.password', ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(hash)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }
    Ok(created)
}

pub async fn setup(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> ApiResult<(CookieJar, StatusCode)> {
    if let Some(locked) = locked(&app) {
        return Err(locked);
    }
    if app.engine.cfg.desktop_token.is_some() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            crate::msg!("server_auth_desktopNoUser"),
        ));
    }
    if db::get_setting(&app.engine.db, "auth.user")
        .await?
        .is_some()
    {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            crate::msg!("server_auth_userExists"),
        ));
    }
    if c.user.trim().is_empty() || c.password.len() < 8 {
        app.login_limiter.record_failure();
        return Err(ApiError::bad_request(crate::msg!(
            "server_auth_credentialsRequired"
        )));
    }
    let hash = hash_off_thread(c.password).await?;
    if !create_user(&app, c.user.trim(), &hash).await? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            crate::msg!("server_auth_userExists"),
        ));
    }
    app.login_limiter.record_success();
    let secure = cookie_secure(&app, &headers);
    Ok((
        new_session(&app, jar, secure).await?,
        StatusCode::NO_CONTENT,
    ))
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
    Json(p): Json<PasswordChange>,
) -> ApiResult<StatusCode> {
    let hash = db::get_setting(&app.engine.db, "auth.password")
        .await?
        .unwrap_or_default();
    if !verify_off_thread(p.current.clone(), hash).await {
        return Err(ApiError::bad_request(crate::msg!(
            "server_auth_wrongCurrentPassword"
        )));
    }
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
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct NewToken {
    token: String,
}

/// Creates a new API token for the browser extension and haul-cnl, instead of their old one;
/// other programs have their own (`api_tokens.rs`). Only its hash is stored; the token is shown once.
pub async fn rotate_token(State(app): State<Arc<App>>) -> ApiResult<Json<NewToken>> {
    let token = random_token();
    db::set_setting(&app.engine.db, "auth.api_token", &sha256_hex(&token)).await?;
    Ok(Json(NewToken { token }))
}

#[cfg(test)]
mod tests;
