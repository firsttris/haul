//! Moving packages in the queue, one or several.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;

use super::{ApiError, ApiResult, App};
use crate::engine::MoveTo;

#[derive(Deserialize)]
struct Move {
    to: MoveTo,
}

#[derive(Deserialize)]
struct Moves {
    ids: Vec<i64>,
    to: MoveTo,
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/packages/move", post(several))
        .route("/packages/{id}/move", post(one))
}

async fn one(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
    Json(b): Json<Move>,
) -> ApiResult<StatusCode> {
    move_packages(&app, &[id], b.to).await
}

/// In one step: moved one by one, the next could push the one before back.
async fn several(State(app): State<Arc<App>>, Json(b): Json<Moves>) -> ApiResult<StatusCode> {
    move_packages(&app, &b.ids, b.to).await
}

async fn move_packages(app: &App, ids: &[i64], to: MoveTo) -> ApiResult<StatusCode> {
    if !app.engine.move_packages(ids, to).await? {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}
