//! `/api/settings/notifications`: Settings → Integration.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};

use super::settings::{self, Input, View};
use super::Message;
use crate::api::{ApiError, ApiResult, App};
use crate::auth::Person;
use crate::events::Topic;
use crate::i18n;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/settings/notifications", get(show).put(save))
        .route("/settings/notifications/test", post(test))
}

async fn show(State(app): State<Arc<App>>) -> ApiResult<Json<View>> {
    let notifier = &app.engine.notifier.0;
    let mut view = settings::view(&notifier.db).await?;
    let row = settings::row(&notifier.db).await?;
    let last = notifier.error.lock().unwrap().clone();
    view.error = last.filter(|(of, _)| *of == row).map(|(_, error)| error);
    Ok(Json(view))
}

/// Only for a person: the messages name every download, and go there from then on.
async fn save(
    State(app): State<Arc<App>>,
    _: Person,
    Json(input): Json<Input>,
) -> ApiResult<Json<View>> {
    let notifier = &app.engine.notifier.0;
    settings::save(&notifier.db, &notifier.secrets, input)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    *notifier.error.lock().unwrap() = None;
    app.engine.events.changed(Topic::Settings);
    show(State(app)).await
}

/// **Send a test**, with the settings as they are saved.
async fn test(State(app): State<Arc<App>>) -> ApiResult<Json<serde_json::Value>> {
    let notifier = &app.engine.notifier.0;
    let config = settings::load(&notifier.db, &notifier.secrets)
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
        .ok_or_else(ApiError::not_found)?;
    let message = Message {
        title: "Haul".into(),
        text: i18n::render(&crate::msg!("server_notify_test"), &config.lang),
    };
    let sent = notifier.send(&config, &message).await;
    sent.map_err(ApiError::bad_request)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
