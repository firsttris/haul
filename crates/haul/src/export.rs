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
use crate::plugins::{host, MatchSpec, Plugin};

/// Counts up when the contract in `docs/plugins.md` ("Running plugins outside Haul") changes so
/// that an older client cannot run the plugins any more.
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
    /// Accounts whose login this server cannot read any more (another `APP_SECRET`).
    unreadable: Vec<Unreadable>,
}

/// Only what a client needs to choose and run a plugin, no paths of this server.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginCode {
    id: String,
    name: String,
    version: String,
    matches: Vec<MatchSpec>,
    domains: Vec<String>,
    account_required: bool,
    has_check: bool,
    has_check_account: bool,
    has_crawl: bool,
    serial: bool,
    crawl_with_account: bool,
    multihoster: bool,
    code: Arc<String>,
}

impl From<Arc<Plugin>> for PluginCode {
    fn from(p: Arc<Plugin>) -> Self {
        Self {
            id: p.id.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
            matches: p.matches.clone(),
            domains: p.domains.clone(),
            account_required: p.account_required,
            has_check: p.has_check,
            has_check_account: p.has_check_account,
            has_crawl: p.has_crawl,
            serial: p.serial,
            crawl_with_account: p.crawl_with_account,
            multihoster: p.multihoster,
            code: p.code(),
        }
    }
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Unreadable {
    id: i64,
    plugin_id: String,
    user: String,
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
    let plugins = engine.plugins.list();
    let mut accounts = Vec::new();
    let mut unreadable = Vec::new();
    // Without its plugin a login is of no use to the client.
    for a in rows
        .into_iter()
        .filter(|a| plugins.iter().any(|p| p.id == a.plugin_id))
    {
        match engine.secrets.decrypt(&a.secret) {
            Ok(secret) => accounts.push(Login {
                id: a.id,
                secret,
                premium: a.premium,
                hosts: a.host_list(),
                plugin_id: a.plugin_id,
                user: a.user,
            }),
            Err(_) => unreadable.push(Unreadable {
                id: a.id,
                plugin_id: a.plugin_id,
                user: a.user,
            }),
        }
    }
    tracing::warn!(
        accounts = accounts.len(),
        unreadable = unreadable.len(),
        "exported the accounts with their logins"
    );
    let export = Export {
        format: FORMAT,
        user_agent: engine.plugins.user_agent().to_string(),
        prelude: host::PRELUDE,
        plugins: plugins.into_iter().map(PluginCode::from).collect(),
        accounts,
        unreadable,
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(export)))
}

#[cfg(test)]
mod tests;
