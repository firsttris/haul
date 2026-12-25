//! Outbound proxy profiles: named HTTP proxies a package's downloads go through.
//!
//! A package keeps the id of its profile (`packages.proxy_id`, NULL = direct). Everything Haul
//! fetches for it (link check, plugin requests, redirects, the transfer) uses clients built
//! with that proxy, which never connects directly: a dead proxy is an error, not a fallback.

use std::sync::Arc;

use anyhow::{anyhow, Result};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::api::{ApiError, ApiResult, App};
use crate::auth::Person;
use crate::crypto::SecretBox;
use crate::db::Db;
use crate::engine::Engine;
use crate::events::Topic;
use crate::util::{now_ms, same_server};

/// A proxy profile with its password decrypted, ready to build HTTP clients.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyProfile {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ProxyProfile {
    /// Fails for an address reqwest cannot use as an HTTP proxy. A login inside the address moves
    /// into the fields: the address is stored readable and shown.
    pub fn new(
        id: i64,
        name: &str,
        url: &str,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<Self> {
        let url = url.trim();
        let parsed =
            url::Url::parse(url).map_err(|_| anyhow!(crate::msg!("server_proxy_badUrl")))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(anyhow!(crate::msg!("server_proxy_badUrl")));
        }
        let filled = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(String::from);
        let mut profile = Self {
            id,
            name: name.trim().to_string(),
            url: url.to_string(),
            username: filled(username.map(str::trim)),
            password: filled(password),
        };
        if !parsed.username().is_empty() || parsed.password().is_some() {
            profile.move_login(parsed);
        }
        Ok(profile)
    }

    /// The fields win over the login in the address, as they always did.
    fn move_login(&mut self, mut url: url::Url) {
        let plain = |s: &str| {
            let decoded = percent_encoding::percent_decode_str(s).decode_utf8_lossy();
            Some(decoded.into_owned()).filter(|s| !s.is_empty())
        };
        if self.username.is_none() {
            self.username = plain(url.username());
            self.password = url.password().and_then(plain).or(self.password.take());
        }
        // Neither fails for an address with a host.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        self.url = url.to_string();
    }

    /// The reqwest proxy for every scheme (`CONNECT` for https targets).
    pub fn to_reqwest(&self) -> reqwest::Proxy {
        let proxy = reqwest::Proxy::all(&self.url).expect("url validated in ProxyProfile::new");
        if self.username.is_none() && self.password.is_none() {
            return proxy;
        }
        // reqwest puts them into the address and decodes them from there.
        let encoded = |s: &Option<String>| {
            let s = s.as_deref().unwrap_or_default();
            percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
        };
        proxy.basic_auth(&encoded(&self.username), &encoded(&self.password))
    }

    /// Changes whenever the address or the login does, so cached clients are rebuilt.
    pub fn fingerprint(&self) -> String {
        format!(
            "{}|{}|{}",
            self.url,
            self.username.as_deref().unwrap_or_default(),
            self.password.as_deref().unwrap_or_default()
        )
    }
}

/// What the settings page shows: everything but the password.
#[derive(Debug, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
struct ProxyView {
    id: i64,
    name: String,
    url: String,
    username: Option<String>,
    has_password: bool,
}

type StoredProfile = (i64, String, String, Option<String>, Option<String>);

/// The profile with `id`, or `None` when it does not exist (deleted) or cannot be read.
pub async fn load(db: &Db, secrets: &SecretBox, id: i64) -> Result<Option<ProxyProfile>> {
    let row: Option<StoredProfile> =
        sqlx::query_as("SELECT id, name, url, username, password FROM proxies WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?;
    let Some((id, name, url, username, password)) = row else {
        return Ok(None);
    };
    let password = password.map(|p| secrets.decrypt(&p)).transpose()?;
    Ok(ProxyProfile::new(id, &name, &url, username.as_deref(), password.as_deref()).ok())
}

/// Profiles from before the login in an address was moved into the fields; on every start.
pub async fn move_logins(db: &Db, secrets: &SecretBox) -> Result<()> {
    let rows: Vec<StoredProfile> = sqlx::query_as(
        "SELECT id, name, url, username, password FROM proxies WHERE url LIKE '%@%'",
    )
    .fetch_all(db)
    .await?;
    for (id, name, url, username, stored) in rows {
        let Ok(profile) = ProxyProfile::new(id, &name, &url, username.as_deref(), None) else {
            continue;
        };
        let password = match &profile.password {
            Some(p) => Some(secrets.encrypt(p)?),
            None => stored,
        };
        sqlx::query("UPDATE proxies SET url = ?, username = ?, password = ? WHERE id = ?")
            .bind(&profile.url)
            .bind(&profile.username)
            .bind(password)
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// Whether a request error means the proxy itself could not be reached: its address refused
/// the connection, was unreachable or did not resolve (a stopped container leaves no name).
/// Through a proxy only the proxy's name is looked up, the target's is the proxy's business. A proxy that answered but could not open the tunnel to the
/// target, or a tunnel that is slow, is not "down": that is the usual network error, retried
/// with backoff.
pub fn is_down(e: &reqwest::Error) -> bool {
    use std::error::Error;
    if !e.is_connect() {
        return false;
    }
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if text.contains("tcp connect error") || text.contains("dns error") {
            return true;
        }
        source = s.source();
    }
    false
}

/// The encrypted session an account saved through proxy profile `proxy`.
pub async fn stored_session(db: &Db, account: i64, proxy: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT session FROM account_sessions WHERE account_id = ? AND proxy_id = ?",
    )
    .bind(account)
    .bind(proxy)
    .fetch_optional(db)
    .await?)
}

pub async fn store_session(
    db: &Db,
    account: i64,
    proxy: i64,
    encrypted: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO account_sessions(account_id, proxy_id, session) VALUES(?, ?, ?)
         ON CONFLICT(account_id, proxy_id) DO UPDATE SET session = excluded.session",
    )
    .bind(account)
    .bind(proxy)
    .bind(encrypted)
    .execute(db)
    .await
    .map(|_| ())
}

impl Engine {
    /// The profile with this id; an error when it was deleted meanwhile. No id is direct.
    /// A download never falls back to a direct connection when its profile is gone.
    pub async fn proxy_profile(&self, id: Option<i64>) -> Result<Option<ProxyProfile>> {
        let Some(id) = id else {
            return Ok(None);
        };
        match load(&self.db, &self.secrets, id).await? {
            Some(p) => Ok(Some(p)),
            None => Err(anyhow!(crate::msg!("server_proxy_gone"))),
        }
    }

    /// The profile of a package.
    pub async fn package_proxy(&self, package_id: i64) -> Result<Option<ProxyProfile>> {
        let id: Option<Option<i64>> =
            sqlx::query_scalar("SELECT proxy_id FROM packages WHERE id = ?")
                .bind(package_id)
                .fetch_optional(&self.db)
                .await?;
        self.proxy_profile(id.flatten()).await
    }

    /// What a request asks for becomes the stored `proxy_id`: `0` is direct, an id must exist,
    /// nothing takes the default profile of the settings.
    pub async fn choose_proxy(&self, asked: Option<i64>) -> Result<Option<i64>> {
        let id = match asked {
            Some(0) => return Ok(None),
            Some(id) => Some(id),
            None => self.settings().default_proxy,
        };
        Ok(self.proxy_profile(id).await?.map(|p| p.id))
    }
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/proxies", get(list).post(create))
        .route("/proxies/{id}", patch(update).delete(delete))
}

async fn list(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<ProxyView>>> {
    let rows = sqlx::query_as(
        "SELECT id, name, url, username, password IS NOT NULL AS has_password
         FROM proxies ORDER BY name COLLATE NOCASE",
    )
    .fetch_all(&app.engine.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    name: String,
    url: String,
    username: Option<String>,
    /// `None` keeps the stored password on an update, for the same proxy only; an empty string
    /// removes it.
    password: Option<String>,
}

async fn create(
    State(app): State<Arc<App>>,
    _: Person,
    Json(i): Json<Input>,
) -> ApiResult<Json<serde_json::Value>> {
    let e = &app.engine;
    let profile = ProxyProfile::new(
        0,
        &i.name,
        &i.url,
        i.username.as_deref(),
        i.password.as_deref(),
    )
    .map_err(|e| ApiError::bad_request(format!("{e}")))?;
    ensure_named(&profile.name)?;
    let password = profile
        .password
        .as_deref()
        .map(|p| e.secrets.encrypt(p))
        .transpose()?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO proxies(name, url, username, password, created_at) VALUES(?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(&profile.name)
    .bind(&profile.url)
    .bind(&profile.username)
    .bind(password)
    .bind(now_ms())
    .fetch_one(&e.db)
    .await
    .map_err(name_taken)?;
    e.events.changed(Topic::Settings);
    Ok(Json(serde_json::json!({ "id": id })))
}

async fn update(
    State(app): State<Arc<App>>,
    _: Person,
    Path(id): Path<i64>,
    Json(i): Json<Input>,
) -> ApiResult<StatusCode> {
    let e = &app.engine;
    let stored = load(&e.db, &e.secrets, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let same = same_server(&stored.url, i.url.trim());
    let no_user = i.username.as_deref().unwrap_or_default().trim().is_empty();
    let password = match i.password {
        Some(p) => Some(p),
        // Without its user name the login is gone.
        None if no_user && (stored.username.is_some() || !same) => None,
        None if stored.password.is_some() && !same => {
            let message = crate::msg!("server_proxy_passwordAgain");
            return Err(ApiError::bad_request(message));
        }
        None => stored.password,
    };
    let profile = ProxyProfile::new(
        id,
        &i.name,
        &i.url,
        i.username.as_deref(),
        password.as_deref(),
    )
    .map_err(|e| ApiError::bad_request(format!("{e}")))?;
    ensure_named(&profile.name)?;
    let password = profile
        .password
        .as_deref()
        .map(|p| e.secrets.encrypt(p))
        .transpose()?;
    sqlx::query("UPDATE proxies SET name = ?, url = ?, username = ?, password = ? WHERE id = ?")
        .bind(&profile.name)
        .bind(&profile.url)
        .bind(&profile.username)
        .bind(password)
        .bind(id)
        .execute(&e.db)
        .await
        .map_err(name_taken)?;
    e.events.changed(Topic::Settings);
    Ok(StatusCode::NO_CONTENT)
}

/// Deleting a profile leaves its packages pointing at it: their downloads then stop with a
/// clear error instead of going out directly. A default pointing at it is cleared.
async fn delete(
    State(app): State<Arc<App>>,
    _: Person,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let e = &app.engine;
    let gone = sqlx::query("DELETE FROM proxies WHERE id = ?")
        .bind(id)
        .execute(&e.db)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::not_found());
    }
    let mut settings = e.settings();
    if settings.default_proxy == Some(id) {
        settings.default_proxy = None;
        e.update_settings(settings).await?;
    }
    e.events.changed(Topic::Settings);
    Ok(StatusCode::NO_CONTENT)
}

fn ensure_named(name: &str) -> ApiResult<()> {
    if name.is_empty() {
        let message = crate::msg!("server_proxy_nameMissing");
        return Err(ApiError::bad_request(message));
    }
    Ok(())
}

fn name_taken(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::new(StatusCode::CONFLICT, crate::msg!("server_proxy_nameTaken"))
        }
        _ => e.into(),
    }
}

#[cfg(test)]
mod login_tests;
#[cfg(test)]
pub(crate) mod tests;
