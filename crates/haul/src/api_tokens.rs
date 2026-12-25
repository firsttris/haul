//! API tokens for programs, one each (Settings → Integration → API tokens): a new or removed one
//! leaves the others alone. The browser extension and `haul-cnl` keep their own token
//! (`auth::rotate_token`). Only hashes are stored; a token is shown once.
//! Only a person makes and removes them: a stolen one must end with its removal.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::api::{ApiError, ApiResult, App};
use crate::auth::Person;
use crate::crypto::{random_token, sha256_hex};
use crate::db::Db;
use crate::events::Topic;
use crate::util::now_ms;

const MAX_NAME: usize = 100;
/// `last_used_at` is written at most this often, not on every request of a polling program.
const USED_EVERY_MS: i64 = 60_000;

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
struct ApiToken {
    id: i64,
    name: String,
    created_at: i64,
    last_used_at: Option<i64>,
}

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/tokens", get(list).post(create))
        .route("/tokens/{id}", delete(remove))
}

/// Whether `token` is one of them, noting that it was used.
pub async fn valid(db: &Db, token: &str) -> bool {
    let known: Result<Option<(i64, Option<i64>)>, _> =
        sqlx::query_as("SELECT id, last_used_at FROM api_tokens WHERE token_hash = ?")
            .bind(sha256_hex(token))
            .fetch_optional(db)
            .await;
    let Ok(Some((id, used))) = known else {
        return false;
    };
    let now = now_ms();
    if used.is_none_or(|at| now - at >= USED_EVERY_MS) {
        let noted = sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(db)
            .await;
        if let Err(e) = noted {
            tracing::warn!(id, "api token: {e:#}");
        }
    }
    true
}

async fn list(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<ApiToken>>> {
    let rows = sqlx::query_as(
        "SELECT id, name, created_at, last_used_at FROM api_tokens ORDER BY name COLLATE NOCASE",
    )
    .fetch_all(&app.engine.db)
    .await?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct Input {
    name: String,
}

#[derive(Serialize)]
struct Created {
    id: i64,
    token: String,
}

async fn create(
    State(app): State<Arc<App>>,
    _: Person,
    Json(i): Json<Input>,
) -> ApiResult<Json<Created>> {
    let name = i.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(ApiError::bad_request(crate::msg!(
            "server_token_nameInvalid",
            max = MAX_NAME
        )));
    }
    let token = random_token();
    let id = sqlx::query_scalar(
        "INSERT INTO api_tokens(name, token_hash, created_at) VALUES(?, ?, ?) RETURNING id",
    )
    .bind(name)
    .bind(sha256_hex(&token))
    .bind(now_ms())
    .fetch_one(&app.engine.db)
    .await
    .map_err(name_taken)?;
    app.engine.events.changed(Topic::Settings);
    Ok(Json(Created { id, token }))
}

async fn remove(
    State(app): State<Arc<App>>,
    _: Person,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let gone = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
        .bind(id)
        .execute(&app.engine.db)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::not_found());
    }
    app.engine.events.changed(Topic::Settings);
    Ok(StatusCode::NO_CONTENT)
}

fn name_taken(e: sqlx::Error) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            ApiError::new(StatusCode::CONFLICT, crate::msg!("server_token_nameTaken"))
        }
        _ => e.into(),
    }
}

#[cfg(test)]
mod tests;
