//! `/api/settings/captcha-solver`: Settings → Captchas.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::api::{ApiError, ApiResult, App};
use crate::auth::Person;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route(
            "/settings/captcha-solver",
            get(get_captcha_solver).put(put_captcha_solver),
        )
        .route(
            "/settings/captcha-solver/balance",
            post(captcha_solver_balance),
        )
        .route(
            "/settings/captcha-solver/resume",
            post(resume_captcha_solver),
        )
}

/// The captcha solving service: its settings (never the key) and its state.
async fn get_captcha_solver(
    State(app): State<Arc<App>>,
) -> ApiResult<Json<crate::solver::settings::View>> {
    let e = &app.engine;
    Ok(Json(
        crate::solver::settings::view(&app.captchas.solver, &e.db, &e.cfg.captcha_solver).await?,
    ))
}

/// Only for a person: the service gets the pages the captchas are on.
async fn put_captcha_solver(
    State(app): State<Arc<App>>,
    _: Person,
    Json(input): Json<crate::solver::settings::Input>,
) -> ApiResult<Json<crate::solver::settings::View>> {
    let e = &app.engine;
    let view = crate::solver::settings::save(
        &app.captchas.solver,
        &e.db,
        &e.secrets,
        &e.cfg.captcha_solver,
        input,
    )
    .await
    .map_err(|e| ApiError::bad_request(e.to_string()))?;
    Ok(Json(view))
}

/// **Balance**: the account's balance at the service (`null` where the service has none).
async fn captcha_solver_balance(State(app): State<Arc<App>>) -> Json<serde_json::Value> {
    Json(match app.captchas.solver.balance().await {
        Ok(balance) => serde_json::json!({ "ok": true, "balance": balance }),
        Err(message) => serde_json::json!({ "ok": false, "message": message }),
    })
}

/// **Try again** after a pause.
async fn resume_captcha_solver(
    State(app): State<Arc<App>>,
) -> ApiResult<Json<crate::solver::settings::View>> {
    app.captchas.solver.resume();
    get_captcha_solver(State(app)).await
}
