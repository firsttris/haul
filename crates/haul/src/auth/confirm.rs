//! For what an API token must not do: a person has to ask, with their password once more.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::{request::Parts, StatusCode};
use axum_extra::extract::cookie::CookieJar;

use super::{forward, login_ok, session_valid, SESSION_COOKIE, WRONG_LOGIN_DELAY};
use crate::api::{ApiError, ApiResult, App};
use crate::db;

/// Who is at the browser, as opposed to a program with an API token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Person {
    /// Logged in with Haul's password.
    Password,
    /// Logged in by a reverse proxy or the desktop's window: Haul has no password for them.
    NoPassword,
}

impl FromRequestParts<Arc<App>> for Person {
    type Rejection = ApiError;

    async fn from_request_parts(req: &mut Parts, app: &Arc<App>) -> ApiResult<Self> {
        // First: a password from before the reverse proxy may still be stored.
        if forward::proxy_user(app, &req.headers, &req.extensions).is_some() {
            return Ok(Self::NoPassword);
        }
        let jar = CookieJar::from_headers(&req.headers);
        let valid = match jar.get(SESSION_COOKIE) {
            Some(session) => session_valid(app, session.value()).await,
            None => false,
        };
        if !valid {
            let message = crate::msg!("server_auth_personOnly");
            return Err(ApiError::new(StatusCode::FORBIDDEN, message));
        }
        Ok(match app.engine.cfg.desktop_token {
            Some(_) => Self::NoPassword,
            None => Self::Password,
        })
    }
}

/// Checks the password as the login does: wrong ones count towards its lock.
pub async fn confirm(app: &Arc<App>, password: &str) -> ApiResult<()> {
    let hash = db::get_setting(&app.engine.db, "auth.password").await?;
    if login_ok(app, true, password.to_string(), hash).await? {
        app.login_limiter.record_success();
        return Ok(());
    }
    tokio::time::sleep(WRONG_LOGIN_DELAY).await;
    let message = crate::msg!("server_auth_wrongCurrentPassword");
    Err(ApiError::bad_request(message))
}
