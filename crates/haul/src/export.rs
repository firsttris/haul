//! What another program needs to resolve links without this server: the accounts with their
//! logins, and the hoster plugins with the prelude they run on. For a script, a second Haul or
//! any other client. It runs the plugins in a JavaScript engine of its own and provides the
//! `__host_*` functions of `plugins/host.rs`.
//!
//! No other part of the API hands out a login. This one asks for Haul's password each time: an
//! API token alone (the browser extension, a script) must not be enough to read them.

use std::sync::Arc;

use axum::extract::State;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::api::{ApiResult, App};
use crate::db::Account;
use crate::plugins::{host, Plugin};

/// Counts up when the `__host_*` functions or the prelude change so that an older client cannot
/// run the plugins any more.
const FORMAT: u32 = 1;

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/export", post(export))
}

#[derive(Deserialize)]
struct Request {
    password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Export {
    format: u32,
    user_agent: String,
    prelude: &'static str,
    plugins: Vec<PluginCode>,
    accounts: Vec<Login>,
}

#[derive(Serialize)]
struct PluginCode {
    #[serde(flatten)]
    plugin: Arc<Plugin>,
    code: Arc<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    id: i64,
    plugin_id: String,
    user: String,
    secret: String,
    premium: Option<bool>,
    hosts: Vec<String>,
}

async fn export(
    State(app): State<Arc<App>>,
    Json(r): Json<Request>,
) -> ApiResult<impl IntoResponse> {
    crate::auth::confirm_password(&app, r.password).await?;
    let engine = &app.engine;
    // In the order the queue tries them (`multihoster_accounts`).
    let rows: Vec<Account> = sqlx::query_as(
        "SELECT * FROM accounts WHERE enabled = 1 AND status != 'invalid'
         ORDER BY traffic_left IS NULL, traffic_left DESC, id",
    )
    .fetch_all(&engine.db)
    .await?;
    let accounts = rows
        .into_iter()
        .map(|a| {
            Ok(Login {
                id: a.id,
                secret: engine.secrets.decrypt(&a.secret)?,
                premium: a.premium,
                hosts: a.host_list(),
                plugin_id: a.plugin_id,
                user: a.user,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let plugins = engine
        .plugins
        .list()
        .into_iter()
        .map(|plugin| PluginCode {
            code: plugin.code(),
            plugin,
        })
        .collect();
    tracing::warn!(
        accounts = accounts.len(),
        "exported the accounts with their logins"
    );
    let export = Export {
        format: FORMAT,
        user_agent: engine.plugins.user_agent().to_string(),
        prelude: host::PRELUDE,
        plugins,
        accounts,
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(export)))
}

#[cfg(test)]
mod tests;
