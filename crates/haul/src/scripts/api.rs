//! The settings page's side of the scripts: what is in the folder, which are on and for which
//! events, how the last runs went, and a Test button. Nothing here creates a file or takes a
//! command: a script is picked by its name from what is already on disk.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{Event, Found, Payload, RunView};
use crate::api::{ApiError, ApiResult, App};
use crate::events::Topic;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/scripts", get(list))
        .route("/scripts/{name}", axum::routing::put(update))
        .route("/scripts/{name}/test", post(test))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScriptView {
    name: String,
    /// False: the file has no execute bit (`chmod +x`), so Haul does not start it.
    executable: bool,
    enabled: bool,
    events: Vec<&'static str>,
    runs: Vec<RunView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScriptsView {
    /// The folder the scripts are looked for in.
    dir: String,
    /// What a script can listen to.
    events: Vec<&'static str>,
    scripts: Vec<ScriptView>,
}

async fn list(State(app): State<Arc<App>>) -> ApiResult<Json<ScriptsView>> {
    let scripts = &app.engine.scripts;
    let chosen: Vec<(String, bool, String)> =
        sqlx::query_as("SELECT name, enabled, events FROM scripts")
            .fetch_all(&app.engine.db)
            .await?;
    let mut views = Vec::new();
    for found in scripts.discover() {
        let (enabled, events) = chosen
            .iter()
            .find(|(n, ..)| *n == found.name)
            .map_or((false, ""), |(_, on, ev)| (*on, ev.as_str()));
        views.push(ScriptView {
            executable: found.executable,
            enabled,
            events: Event::ALL
                .into_iter()
                .map(Event::name)
                .filter(|e| events.split(',').any(|x| x == *e))
                .collect(),
            runs: scripts.runs(&found.name).await?,
            name: found.name,
        });
    }
    Ok(Json(ScriptsView {
        dir: scripts.dir().display().to_string(),
        events: Event::ALL.into_iter().map(Event::name).collect(),
        scripts: views,
    }))
}

#[derive(Deserialize)]
struct Choice {
    enabled: bool,
    events: Vec<String>,
}

/// A script that is in the folder, else 404: the name is only ever compared with the folder's
/// files.
fn existing(app: &App, name: &str) -> ApiResult<Found> {
    app.engine
        .scripts
        .find(name)
        .ok_or_else(ApiError::not_found)
}

async fn update(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    Json(c): Json<Choice>,
) -> ApiResult<StatusCode> {
    let script = existing(&app, &name)?;
    let mut events = Vec::new();
    for e in &c.events {
        let event = Event::parse(e).ok_or_else(|| {
            ApiError::bad_request(crate::msg!("server_scripts_unknownEvent", event = e))
        })?;
        if !events.contains(&event.name()) {
            events.push(event.name());
        }
    }
    if c.enabled && !script.executable {
        return Err(ApiError::bad_request(crate::msg!(
            "server_scripts_notExecutable",
            name = script.name
        )));
    }
    sqlx::query(
        "INSERT INTO scripts(name, enabled, events) VALUES(?, ?, ?)
         ON CONFLICT(name) DO UPDATE SET enabled = excluded.enabled, events = excluded.events",
    )
    .bind(&script.name)
    .bind(c.enabled)
    .bind(events.join(","))
    .execute(&app.engine.db)
    .await?;
    app.engine.events.changed(Topic::Scripts);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
struct TestInput {
    /// The event to send; the first one the script listens to, else `package.finished`.
    event: Option<String>,
}

/// **Test**: runs the script with a made-up event, also while it is off. It starts in the
/// background, like a real run, and shows up in the script's runs when it ends.
async fn test(
    State(app): State<Arc<App>>,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<StatusCode> {
    let script = existing(&app, &name)?;
    if !script.executable {
        return Err(ApiError::bad_request(crate::msg!(
            "server_scripts_notExecutable",
            name = script.name
        )));
    }
    // No body is as good as `{}`.
    let asked = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<TestInput>(&body)
            .map_err(|e| ApiError::bad_request(e.to_string()))?
            .event
    };
    let event = match asked.as_deref() {
        Some(name) => Event::parse(name).ok_or_else(|| {
            ApiError::bad_request(crate::msg!("server_scripts_unknownEvent", event = name))
        })?,
        None => first_event(&app, &script.name)
            .await?
            .unwrap_or(Event::PackageFinished),
    };
    let payload = Payload::sample(event, &app.engine.cfg.done_dir);
    let timeout = app.engine.settings().script_timeout();
    tokio::spawn(app.engine.scripts.clone().run(script, payload, timeout));
    Ok(StatusCode::ACCEPTED)
}

async fn first_event(app: &App, name: &str) -> ApiResult<Option<Event>> {
    let events: Option<String> = sqlx::query_scalar("SELECT events FROM scripts WHERE name = ?")
        .bind(name)
        .fetch_optional(&app.engine.db)
        .await?;
    Ok(events
        .as_deref()
        .and_then(|e| e.split(',').find_map(Event::parse)))
}
