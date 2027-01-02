//! What another program needs to resolve links without this server: the hoster plugins with the
//! prelude they run on. For a script, a second Haul or any other client. It runs the plugins in a
//! JavaScript engine of its own and provides the `__host_*` functions of `plugins/host.rs`.
//!
//! No logins: a client that wants to use an account asks for them itself.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

use crate::api::App;
use crate::plugins::{host, AccountForm, MatchSpec, Plugin};

/// Counts up when the contract in `docs/plugins.md` ("Running plugins outside Haul") changes so
/// that an older client cannot run the plugins any more.
const FORMAT: u32 = 1;

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/plugins/export", get(export))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Export {
    format: u32,
    user_agent: String,
    prelude: &'static str,
    plugins: Vec<PluginCode>,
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
    account: Option<AccountForm>,
    has_check: bool,
    has_check_many: bool,
    has_check_account: bool,
    has_crawl: bool,
    folders: Vec<MatchSpec>,
    serial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_free_downloads: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    free_parallel_after_secs: Option<u64>,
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
            account: p.account.clone(),
            has_check: p.has_check,
            has_check_many: p.has_check_many,
            has_check_account: p.has_check_account,
            has_crawl: p.has_crawl,
            folders: p.folders.clone(),
            serial: p.serial,
            max_free_downloads: p.max_free_downloads,
            free_parallel_after_secs: p.free_parallel_after_secs,
            crawl_with_account: p.crawl_with_account,
            multihoster: p.multihoster,
            code: p.code(),
        }
    }
}

async fn export(State(app): State<Arc<App>>) -> Json<Export> {
    let plugins = &app.engine.plugins;
    Json(Export {
        format: FORMAT,
        user_agent: plugins.user_agent().to_string(),
        prelude: host::PRELUDE,
        plugins: plugins.list().into_iter().map(PluginCode::from).collect(),
    })
}

#[cfg(test)]
mod tests;
