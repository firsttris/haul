//! Settings and logins in one file, for a new server or after a broken disk. The file holds the
//! passwords of the accounts, so it is encrypted, and only a person gets it, not an API token.
//! Not in it: downloads, Haul's own login, API tokens, scripts and plugins.

mod content;
#[cfg(test)]
mod restore_tests;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Json, Router};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::api::{ApiError, ApiResult, App};
use crate::auth::{self, Person};
use crate::crypto::SecretBox;
use content::{Content, Restored};

/// Raised when an older Haul could not read the file any more.
const FORMAT: u32 = 1;
/// Whatever was saved can be restored: a long list of archive passwords is more than axum takes.
const MAX_FILE: usize = 64 * 1024 * 1024;

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/backup", post(save)).route(
        "/backup/restore",
        post(restore).layer(DefaultBodyLimit::max(MAX_FILE)),
    )
}

#[derive(Serialize, Deserialize)]
struct File {
    /// The version that wrote it, for a person who opens it.
    haul: String,
    format: u32,
    salt: String,
    data: String,
}

async fn secrets(password: String, salt: [u8; 16]) -> ApiResult<SecretBox> {
    // As much memory as a login takes, so also one after the other.
    let permit = auth::hash_permit().await;
    let secrets = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        SecretBox::from_password(&password, &salt)
    });
    Ok(secrets.await??)
}

#[derive(Deserialize)]
struct SaveInput {
    /// Haul's own. Where Haul has none (`Person::NoPassword`), any new one.
    password: String,
}

#[derive(Serialize)]
struct Saved {
    file: File,
    /// Logins that could not be read (after another `APP_SECRET`) and are not in the file.
    unreadable: Vec<String>,
}

async fn save(
    State(app): State<Arc<App>>,
    person: Person,
    Json(input): Json<SaveInput>,
) -> ApiResult<Json<Saved>> {
    match person {
        Person::Password => auth::confirm(&app, &input.password).await?,
        Person::NoPassword if input.password.len() < 8 => {
            let message = crate::msg!("server_auth_newPasswordTooShort");
            return Err(ApiError::bad_request(message));
        }
        Person::NoPassword => {}
    }
    let (content, unreadable) = Content::collect(&app.engine).await?;
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let secrets = secrets(input.password, salt).await?;
    let file = File {
        haul: env!("CARGO_PKG_VERSION").into(),
        format: FORMAT,
        salt: B64.encode(salt),
        data: secrets.encrypt(&serde_json::to_string(&content)?)?,
    };
    tracing::info!("backup of the settings and accounts saved");
    Ok(Json(Saved { file, unreadable }))
}

#[derive(Deserialize)]
struct RestoreInput {
    /// The one the file was saved with.
    password: String,
    file: serde_json::Value,
}

async fn restore(
    State(app): State<Arc<App>>,
    _: Person,
    Json(input): Json<RestoreInput>,
) -> ApiResult<Json<Restored>> {
    let not_one = || ApiError::bad_request(crate::msg!("server_backup_notOne"));
    let file: File = serde_json::from_value(input.file).map_err(|_| not_one())?;
    if file.format > FORMAT {
        let message = crate::msg!("server_backup_newer", version = file.haul);
        return Err(ApiError::bad_request(message));
    }
    let salt = B64.decode(&file.salt).map_err(|_| not_one())?;
    let salt = salt.try_into().map_err(|_| not_one())?;
    let secrets = secrets(input.password, salt).await?;
    let data = secrets
        .decrypt(&file.data)
        .map_err(|_| ApiError::bad_request(crate::msg!("server_backup_wrongPassword")))?;
    let content: Content = serde_json::from_str(&data).map_err(|_| not_one())?;
    Ok(Json(content.restore(&app).await?))
}
