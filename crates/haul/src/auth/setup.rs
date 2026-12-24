//! The first login. Without `HAUL_USER`/`HAUL_PASSWORD` it is created in the web UI, with a
//! one-time code from the log: whoever only reaches the port cannot take over the installation.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use axum_extra::extract::cookie::CookieJar;
use rand::Rng;
use serde::Deserialize;

use super::hashing::hash_off_thread;
use super::{cookie_secure, locked, new_session, WRONG_LOGIN_DELAY};
use crate::api::{ApiError, ApiResult, App};
use crate::crypto::{constant_time_eq, sha256_hex};
use crate::db;

/// Without the characters that look alike (I/1, O/0); 32 of them, so every byte is fair.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const GROUPS: usize = 3;
const GROUP_LENGTH: usize = 4;

/// The code of this run, `None` once there is a user (and always in the desktop mode).
#[derive(Default)]
pub struct SetupCode(Mutex<Option<String>>);

impl SetupCode {
    /// Makes a new code, like `K7QM-2XRD-94TB`.
    pub fn create(&self) -> String {
        let mut bytes = [0u8; GROUPS * GROUP_LENGTH];
        rand::rng().fill_bytes(&mut bytes);
        let groups: Vec<String> = bytes
            .chunks(GROUP_LENGTH)
            .map(|group| {
                let letter = |b: &u8| char::from(ALPHABET[usize::from(b % 32)]);
                group.iter().map(letter).collect()
            })
            .collect();
        let code = groups.join("-");
        *self.0.lock().unwrap() = Some(code.clone());
        code
    }

    /// Checks a code and counts a wrong one, one request at a time: guesses sent all at once
    /// cannot slip past the lock.
    fn check(&self, app: &App, given: &str) -> ApiResult<bool> {
        let code = self.0.lock().unwrap();
        if let Some(locked) = locked(app) {
            return Err(locked);
        }
        let ok = fits(code.as_deref(), given);
        if !ok {
            app.login_limiter.record_failure();
        }
        Ok(ok)
    }

    #[cfg(test)]
    fn matches(&self, given: &str) -> bool {
        fits(self.0.lock().unwrap().as_deref(), given)
    }

    fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }

    #[cfg(test)]
    pub fn current(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
}

/// Case, spaces and dashes do not matter. Compared as hashes in constant time.
fn fits(code: Option<&str>, given: &str) -> bool {
    let hash = |code: &str| {
        let letters: String = code.chars().filter(char::is_ascii_alphanumeric).collect();
        sha256_hex(&letters.to_ascii_uppercase())
    };
    code.is_some_and(|c| constant_time_eq(hash(c).as_bytes(), hash(given).as_bytes()))
}

/// The code in a frame, to stand out in the log. In German too: the log is all that people who
/// installed Haul from a NAS's web interface get to see.
fn notice(code: &str) -> String {
    let line = "=".repeat(60);
    format!(
        "\n{line}\n\n   Haul setup code:   {code}\n   Einrichtungscode:  {code}\n\n   \
         Type it into the setup page in your browser.\n   \
         New at every start until there is a login.\n\n{line}\n"
    )
}

/// At the start: a new code in the log while there is no user.
pub(super) async fn announce_code(app: &App) -> anyhow::Result<()> {
    let user = db::get_setting(&app.engine.db, "auth.user").await?;
    if user.is_none() && app.engine.cfg.desktop_token.is_none() {
        let code = app.setup_code.create();
        // A warning, so that it shows with RUST_LOG=warn too
        tracing::warn!(
            "no login yet: open the web UI and create it\n{}",
            notice(&code)
        );
    }
    Ok(())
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

#[derive(Deserialize)]
pub struct NewUser {
    user: String,
    password: String,
    /// Missing in requests of an old UI: refused like a wrong one.
    #[serde(default)]
    code: String,
}

pub async fn setup(
    State(app): State<Arc<App>>,
    jar: CookieJar,
    headers: HeaderMap,
    Json(new): Json<NewUser>,
) -> ApiResult<(CookieJar, StatusCode)> {
    let user_exists = || ApiError::new(StatusCode::CONFLICT, crate::msg!("server_auth_userExists"));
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
        return Err(user_exists());
    }
    if !app.setup_code.check(&app, &new.code)? {
        tokio::time::sleep(WRONG_LOGIN_DELAY).await;
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            crate::msg!("server_auth_wrongSetupCode"),
        ));
    }
    if new.user.trim().is_empty() || new.password.len() < 8 {
        return Err(ApiError::bad_request(crate::msg!(
            "server_auth_credentialsRequired"
        )));
    }
    let hash = hash_off_thread(new.password).await?;
    if !create_user(&app, new.user.trim(), &hash).await? {
        return Err(user_exists());
    }
    app.setup_code.clear();
    app.login_limiter.record_success();
    let secure = cookie_secure(&app, &headers);
    Ok((
        new_session(&app, jar, secure).await?,
        StatusCode::NO_CONTENT,
    ))
}

#[cfg(test)]
mod tests;
