use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};

use crate::auth;
use crate::db::{self, status, Account, Package, Settings};
use crate::engine::extract::is_archive;
use crate::engine::{AddLinks, Engine, MoveTo};
use crate::events::Topic;
use crate::plugins::{LoadError, Plugin};
use crate::util::now_ms;

mod errors;
mod packages;

pub struct App {
    pub engine: Arc<Engine>,
    pub captchas: Arc<crate::captcha::Captchas>,
    pub login_limiter: crate::login_limit::LoginLimiter,
    pub setup_code: auth::SetupCode,
}

#[derive(Clone, Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, crate::msg!("server_api_notFound"))
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        let e = e.into();
        tracing::error!("api: {e:#}");
        // Internal errors stay in the log: paths and parser details are nothing for clients.
        // Messages written for the user are sent, without the text around them.
        let message = e
            .chain()
            .find_map(|cause| crate::i18n::first_message(&cause.to_string()))
            .unwrap_or_else(|| crate::msg!("server_api_internalError"));
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        errors::answer(self.status, &self.message)
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn router(app: Arc<App>) -> Router {
    let protected = Router::new()
        .merge(packages::routes())
        .route(
            "/packages/{id}",
            patch(update_package).delete(delete_package),
        )
        .route("/packages/move", post(move_packages))
        .route("/packages/{id}/start", post(start_package))
        .route("/packages/{id}/move", post(move_package))
        .route("/packages/{id}/pause", post(pause_package))
        .route("/packages/{id}/resume", post(resume_package))
        .route("/packages/{id}/check", post(check_package))
        .route("/packages/{id}/extract", post(extract_package))
        .route("/links", post(add_links))
        .route("/downloads/{id}", axum::routing::delete(delete_download))
        .route("/downloads/{id}/pause", post(pause_download))
        .route("/downloads/{id}/resume", post(resume_download))
        .route("/downloads/pause-all", post(pause_all))
        .route("/downloads/resume-all", post(resume_all))
        .route("/downloads/clear-finished", post(clear_finished))
        .route("/stats", get(crate::stats::stats))
        .route("/events", get(events))
        .route("/accounts", get(list_accounts).post(create_account))
        .route("/accounts/order", put(order_accounts))
        .route(
            "/accounts/{id}",
            patch(update_account).delete(delete_account),
        )
        .route("/accounts/{id}/check", post(check_account))
        .route("/files", get(list_files))
        .route("/files/delete", post(delete_files))
        .route("/files/delete-archives", post(delete_archives))
        .route("/files/extract", post(extract_files))
        .route("/files/move", post(move_files))
        .route("/files/mkdir", post(make_folder))
        .route("/files/folders", get(list_folders))
        .route("/plugins", get(list_plugins))
        .route("/plugins/reload", post(reload_plugins))
        .route("/settings", get(get_settings).put(put_settings))
        .route("/speed", post(switch_speed))
        .route("/settings/api-token", post(auth::rotate_token))
        .route("/settings/cloudflare-test", post(test_cloudflare_solver))
        .route("/ytdlp", get(ytdlp_state))
        .route("/ytdlp/update", post(ytdlp_update))
        .route(
            "/settings/archive-passwords",
            get(get_archive_passwords).put(put_archive_passwords),
        )
        .route("/auth/password", post(auth::change_password))
        .route("/captchas", get(list_captchas))
        .route("/captchas/{id}/cancel", post(cancel_captcha))
        .merge(crate::api_tokens::routes())
        .merge(crate::export::routes())
        .merge(crate::solver::api::routes())
        .merge(crate::notify::routes())
        .merge(crate::backup::routes())
        .merge(crate::proxy::routes())
        .merge(crate::desktop::routes())
        .merge(crate::scripts::routes())
        .nest("/cnl", crate::cnl::router(app.engine.clone()))
        .route_layer(middleware::from_fn(to_the_end))
        .route_layer(middleware::from_fn_with_state(
            app.clone(),
            auth::require_auth,
        ));

    Router::new()
        .route(
            "/health",
            get(|| async { Json(serde_json::json!({ "status": "ok" })) }),
        )
        .route("/auth/state", get(auth::state))
        .route("/auth/setup", post(auth::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/desktop", post(auth::desktop_login))
        // The userscript answers from the hoster's page, without the UI's login: the
        // challenge's one-time secret is the proof.
        .route("/captcha/solve", post(solve_captcha))
        .route("/captcha/haul-captcha.user.js", get(captcha_userscript))
        .merge(protected)
        .fallback(async || ApiError::not_found())
        .layer(middleware::from_fn(errors::uniform))
        .with_state(app)
}

/// What changes something runs in a task of its own: a client that hangs up drops the request's
/// future, and with it half of what "clear finished" or moving some files still had to do.
async fn to_the_end(req: Request, next: Next) -> Response {
    if req.method().is_safe() {
        return next.run(req).await;
    }
    let done = tokio::spawn(next.run(req)).await;
    done.unwrap_or_else(|e| ApiError::from(e).into_response())
}

// ---- packages & downloads ----------------------------------------------------------

async fn add_links(
    State(app): State<Arc<App>>,
    Json(req): Json<AddLinks>,
) -> ApiResult<Json<serde_json::Value>> {
    let id = app
        .engine
        .add_links(req)
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(serde_json::json!({ "packageId": id })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageUpdate {
    name: Option<String>,
    target_dir: Option<String>,
    passwords: Option<String>,
    /// The proxy profile of the package; `0` is direct.
    proxy: Option<i64>,
}

async fn update_package(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
    Json(u): Json<PackageUpdate>,
) -> ApiResult<StatusCode> {
    let db = &app.engine.db;
    db::get_package(db, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    // First: it can fail, and then nothing is changed.
    if let Some(dir) = u.target_dir {
        app.engine.change_folder(id, &dir).await.map_err(bad)?;
    }
    if let Some(name) = u.name.filter(|n| !n.trim().is_empty()) {
        sqlx::query("UPDATE packages SET name = ? WHERE id = ?")
            .bind(name.trim())
            .bind(id)
            .execute(db)
            .await?;
    }
    if let Some(proxy) = u.proxy {
        // `0` is direct. A profile that does not exist is refused, never read as direct.
        let proxy_id = app
            .engine
            .proxy_profile(Some(proxy).filter(|p| *p != 0))
            .await
            .map_err(|e| ApiError::bad_request(format!("{e:#}")))?
            .map(|p| p.id);
        sqlx::query("UPDATE packages SET proxy_id = ? WHERE id = ?")
            .bind(proxy_id)
            .bind(id)
            .execute(db)
            .await?;
    }
    if let Some(pw) = u.passwords {
        sqlx::query("UPDATE packages SET passwords = ? WHERE id = ?")
            .bind(Some(pw).filter(|p| !p.trim().is_empty()))
            .bind(id)
            .execute(db)
            .await?;
    }
    app.engine.events.changed(Topic::Downloads);
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_package(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let ids = app.engine.package_ids(id).await?;
    app.engine.delete(&ids).await?;
    sqlx::query("DELETE FROM packages WHERE id = ?")
        .bind(id)
        .execute(&app.engine.db)
        .await?;
    app.engine.events.changed(Topic::Downloads);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct QueueMove {
    to: MoveTo,
}

async fn move_package(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
    Json(b): Json<QueueMove>,
) -> ApiResult<StatusCode> {
    if !app.engine.move_package(id, b.to).await? {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct QueueMoves {
    ids: Vec<i64>,
    to: MoveTo,
}

/// Several at once, in one step: moved one by one, the next could push the one before back.
async fn move_packages(
    State(app): State<Arc<App>>,
    Json(b): Json<QueueMoves>,
) -> ApiResult<StatusCode> {
    if !app.engine.move_packages(&b.ids, b.to).await? {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `downloadIds`: only these (the checked files in the Linksammler); without a body: all.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DownloadIds {
    download_ids: Vec<i64>,
}

async fn start_package(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
    body: Option<Json<DownloadIds>>,
) -> ApiResult<StatusCode> {
    match body {
        Some(Json(b)) => {
            app.engine
                .start_selected(id, &b.download_ids)
                .await
                .map_err(bad)?;
        }
        None => app.engine.start_package(id).await?,
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn pause_package(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let ids = app.engine.package_ids(id).await?;
    app.engine.pause(&ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume_package(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let ids = app.engine.package_ids(id).await?;
    app.engine.resume(&ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn check_package(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    let engine = app.engine.clone();
    tokio::spawn(async move {
        let _ = engine.check_package(id).await;
    });
    Ok(StatusCode::ACCEPTED)
}

async fn extract_package(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let engine = app.engine.clone();
    tokio::spawn(async move {
        let _ = engine.extract_package(id).await;
    });
    Ok(StatusCode::ACCEPTED)
}

async fn delete_download(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    app.engine.delete(&[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn pause_download(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    app.engine.pause(&[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume_download(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    app.engine.resume(&[id]).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn pause_all(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    let ids = app
        .engine
        .ids_with_status(&[status::QUEUED, status::RESOLVING, status::DOWNLOADING])
        .await?;
    app.engine.pause(&ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume_all(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    let ids = app.engine.ids_with_status(&[status::PAUSED]).await?;
    app.engine.resume(&ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// An unknown field is refused: a misspelled one would clear all.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClearFinished {
    download_ids: Option<Vec<i64>>,
}

/// `downloadIds`: only the finished ones of these; without them: all. The route once took no body,
/// so clients may send an empty one, with any content type.
async fn clear_finished(State(app): State<Arc<App>>, body: Bytes) -> ApiResult<StatusCode> {
    let only = match body.trim_ascii() {
        b"" => ClearFinished::default(),
        json => serde_json::from_slice(json).map_err(|e| ApiError::bad_request(e.to_string()))?,
    };
    app.engine
        .clear_finished(only.download_ids.as_deref())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- events ----------------------------------------------------------------------

async fn events(State(app): State<Arc<App>>, Extension(login): Extension<auth::Login>) -> Response {
    let events = app.engine.events.subscribe();
    let stopping = app.engine.stopping();
    crate::events::stream(events, async move {
        tokio::select! {
            () = stopping => {}
            () = login.ended(app) => {}
        }
    })
}

// ---- accounts ----------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountView {
    #[serde(flatten)]
    account: Account,
    plugin_name: Option<String>,
    /// Multihosters: the hosters the account downloads from.
    hosts: Vec<String>,
    /// Multihosters: the account's place in the order they are asked, from 0.
    multihoster_rank: Option<usize>,
}

async fn list_accounts(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<AccountView>>> {
    let mut rank = 0..;
    let mut views: Vec<AccountView> = db::accounts_by_priority(&app.engine.db)
        .await?
        .into_iter()
        .map(|a| {
            let plugin = app.engine.plugins.get(&a.plugin_id);
            AccountView {
                multihoster_rank: plugin
                    .as_ref()
                    .filter(|p| p.multihoster)
                    .and_then(|_| rank.next()),
                plugin_name: plugin.map(|p| p.name.clone()),
                hosts: a.host_list(),
                account: a,
            }
        })
        .collect();
    views.sort_by(|a, b| {
        (&a.account.plugin_id, a.account.id).cmp(&(&b.account.plugin_id, b.account.id))
    });
    Ok(Json(views))
}

#[derive(Deserialize)]
struct AccountOrder {
    ids: Vec<i64>,
}

/// The order in which the multihoster accounts are asked, first one first.
async fn order_accounts(
    State(app): State<Arc<App>>,
    Json(o): Json<AccountOrder>,
) -> ApiResult<StatusCode> {
    db::set_account_priority(&app.engine.db, &o.ids).await?;
    app.engine.events.changed(Topic::Accounts);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewAccount {
    plugin_id: String,
    #[serde(default)]
    user: String,
    secret: String,
}

async fn create_account(
    State(app): State<Arc<App>>,
    Json(n): Json<NewAccount>,
) -> ApiResult<Json<serde_json::Value>> {
    if app.engine.plugins.get(&n.plugin_id).is_none() {
        return Err(ApiError::bad_request(crate::msg!(
            "server_api_unknownPlugin"
        )));
    }
    if n.secret.is_empty() {
        return Err(ApiError::bad_request(crate::msg!(
            "server_api_secretMissing"
        )));
    }
    let secret = app.engine.secrets.encrypt(&n.secret)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts(plugin_id, user, secret, created_at) VALUES(?, ?, ?, ?) RETURNING id",
    )
    .bind(&n.plugin_id)
    .bind(n.user.trim())
    .bind(secret)
    .bind(now_ms())
    .fetch_one(&app.engine.db)
    .await?;
    app.engine.events.changed(Topic::Accounts);
    spawn_account_check(&app, id);
    Ok(Json(serde_json::json!({ "id": id })))
}

#[derive(Deserialize)]
struct AccountUpdate {
    enabled: Option<bool>,
    user: Option<String>,
    secret: Option<String>,
}

async fn update_account(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
    Json(u): Json<AccountUpdate>,
) -> ApiResult<StatusCode> {
    let db = &app.engine.db;
    let acc = db::get_account(db, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if let Some(e) = u.enabled {
        sqlx::query("UPDATE accounts SET enabled = ? WHERE id = ?")
            .bind(e)
            .bind(id)
            .execute(db)
            .await?;
    }
    let mut recheck = false;
    if let Some(user) = u.user {
        sqlx::query("UPDATE accounts SET user = ? WHERE id = ?")
            .bind(user.trim())
            .bind(id)
            .execute(db)
            .await?;
        recheck = true;
    }
    if let Some(secret) = u.secret.filter(|s| !s.is_empty()) {
        sqlx::query("UPDATE accounts SET secret = ? WHERE id = ?")
            .bind(app.engine.secrets.encrypt(&secret)?)
            .bind(id)
            .execute(db)
            .await?;
        recheck = true;
    }
    if recheck {
        // New credentials: the old session belongs to the old login.
        app.engine.plugins.forget_account(&acc.plugin_id, id);
        sqlx::query("UPDATE accounts SET session = NULL WHERE id = ?")
            .bind(id)
            .execute(db)
            .await?;
        // The sessions through proxy profiles too: else they come back on the next download.
        sqlx::query("DELETE FROM account_sessions WHERE account_id = ?")
            .bind(id)
            .execute(db)
            .await?;
        spawn_account_check(&app, id);
    }
    app.engine.events.changed(Topic::Accounts);
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_account(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    if let Some(acc) = db::get_account(&app.engine.db, id).await? {
        app.engine.plugins.forget_account(&acc.plugin_id, id);
    }
    sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(id)
        .execute(&app.engine.db)
        .await?;
    app.engine.events.changed(Topic::Accounts);
    Ok(StatusCode::NO_CONTENT)
}

async fn check_account(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    app.engine.check_account(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn spawn_account_check(app: &App, id: i64) {
    let engine = app.engine.clone();
    tokio::spawn(async move {
        if let Err(e) = engine.check_account(id).await {
            tracing::warn!(id, "account check: {e:#}");
        }
    });
}

// ---- Fertig view: the done folder ------------------------------------------------

#[derive(Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderPackage {
    id: i64,
    name: String,
    extract: Option<String>,
    extract_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileView {
    #[serde(flatten)]
    entry: crate::files::Entry,
    /// For folders: the Haul package they belong to.
    package: Option<FolderPackage>,
    /// For folders: archive files directly inside (volumes count one by one).
    archives: usize,
    /// For folders: extraction running, in percent.
    extracting: Option<u8>,
    /// For folders: last extraction error from the Fertig view.
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderView {
    path: String,
    root: String,
    entries: Vec<FileView>,
    /// Extraction running in the listed folder itself, in percent.
    extracting: Option<u8>,
    error: Option<String>,
}

fn bad(e: anyhow::Error) -> ApiError {
    ApiError::bad_request(format!("{e:#}"))
}

async fn list_files(
    State(app): State<Arc<App>>,
    Query(q): Query<PathQuery>,
) -> ApiResult<Json<FolderView>> {
    let engine = &app.engine;
    let root = engine.done_dir();
    tokio::fs::create_dir_all(&root).await?;
    let dir = crate::files::resolve(&root, &q.path).map_err(bad)?;
    if !dir.is_dir() {
        return Err(ApiError::bad_request(crate::msg!("server_api_notAFolder")));
    }
    let packages: Vec<Package> = sqlx::query_as("SELECT * FROM packages")
        .fetch_all(&engine.db)
        .await?;
    let package_dirs: Vec<std::path::PathBuf> =
        packages.iter().map(|p| engine.package_dir(p)).collect();
    // All file system work off the async runtime: on a network drive it takes a while.
    // Per entry: the package whose folder it is (by real location) and its archive count.
    let listing = {
        let (root, dir) = (root.clone(), dir.clone());
        tokio::task::spawn_blocking(move || {
            let listing = crate::files::list(&root, &dir)?;
            let owners = crate::files::owners(&dir, &package_dirs);
            let listing: Vec<(crate::files::Entry, Option<usize>, usize)> = listing
                .into_iter()
                .map(|entry| {
                    if !entry.dir {
                        return (entry, None, 0);
                    }
                    let full = dir.join(&entry.name);
                    let package = owners.get(&full).copied();
                    let names = crate::files::file_names(&full);
                    let archives = names.iter().filter(|n| is_archive(n)).count();
                    (entry, package, archives)
                })
                .collect();
            anyhow::Ok(listing)
        })
        .await?
        .map_err(bad)?
    };
    let errors = engine.folder_errors.lock().unwrap().clone();
    let entries = listing
        .into_iter()
        .map(|(entry, package, archives)| {
            let package = package.map(|i| &packages[i]).map(|p| FolderPackage {
                id: p.id,
                name: p.name.clone(),
                extract: p.extract.clone(),
                extract_error: p.extract_error.clone(),
            });
            FileView {
                extracting: entry
                    .dir
                    .then(|| engine.extract_progress_of(&entry.path))
                    .flatten(),
                error: errors.get(&entry.path).cloned(),
                entry,
                package,
                archives,
            }
        })
        .collect();
    let path = crate::files::relative(&root, &dir);
    Ok(Json(FolderView {
        extracting: engine.extract_progress_of(&path),
        error: errors.get(&path).cloned(),
        path,
        root: root.display().to_string(),
        entries,
    }))
}

#[derive(Deserialize)]
struct PathsBody {
    paths: Vec<String>,
}

async fn delete_files(
    State(app): State<Arc<App>>,
    Json(b): Json<PathsBody>,
) -> ApiResult<StatusCode> {
    let root = &app.engine.done_dir();
    // Check every path before deleting anything.
    let resolved = b
        .paths
        .iter()
        .map(|p| crate::files::resolve_entry(root, p))
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(bad)?;
    for (path, full) in b.paths.iter().zip(resolved) {
        // By the resolved path: `Pkg/`, `./Pkg` and `Pkg` are the same folder.
        if app
            .engine
            .extracting_near(&crate::files::relative(root, &full))
        {
            return Err(ApiError::bad_request(crate::msg!(
                "server_api_extracting",
                path = path
            )));
        }
        crate::files::delete(&full)
            .await
            .map_err(|e| bad(anyhow::anyhow!("{path}: {e}")))?;
        tracing::info!(path, "deleted from done folder");
    }
    app.engine.events.changed(Topic::Files);
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_archives(
    State(app): State<Arc<App>>,
    Json(b): Json<PathsBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let root = &app.engine.done_dir();
    let dirs = b
        .paths
        .iter()
        .map(|p| crate::files::resolve(root, p))
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(bad)?;
    let mut deleted = 0;
    for (path, dir) in b.paths.iter().zip(dirs) {
        if !dir.is_dir() {
            continue;
        }
        if app
            .engine
            .extracting_near(&crate::files::relative(root, &dir))
        {
            return Err(ApiError::bad_request(crate::msg!(
                "server_api_extracting",
                path = path
            )));
        }
        let names = {
            let dir = dir.clone();
            tokio::task::spawn_blocking(move || crate::files::file_names(&dir)).await?
        };
        for name in names.iter().filter(|n| is_archive(n)) {
            tokio::fs::remove_file(dir.join(name)).await?;
            deleted += 1;
        }
    }
    app.engine.events.changed(Topic::Files);
    Ok(Json(serde_json::json!({ "deleted": deleted })))
}

async fn extract_files(
    State(app): State<Arc<App>>,
    Json(b): Json<PathsBody>,
) -> ApiResult<StatusCode> {
    // Reads the folders of the selected files: off the async runtime.
    let engine = app.engine.clone();
    tokio::task::spawn_blocking(move || engine.extract_paths(&b.paths))
        .await?
        .map_err(bad)?;
    app.engine.events.changed(Topic::Files);
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct MoveBody {
    paths: Vec<String>,
    /// Destination folder, relative to the done folder ("" = top level).
    to: String,
}

async fn move_files(State(app): State<Arc<App>>, Json(b): Json<MoveBody>) -> ApiResult<StatusCode> {
    let root = &app.engine.done_dir();
    let dest = crate::files::resolve(root, &b.to).map_err(bad)?;
    if !dest.is_dir() {
        return Err(ApiError::bad_request(crate::msg!(
            "server_api_targetNotAFolder"
        )));
    }
    let sources = b
        .paths
        .iter()
        .map(|p| crate::files::resolve_entry(root, p))
        .collect::<anyhow::Result<Vec<_>>>()
        .map_err(bad)?;
    for (path, src) in b.paths.iter().zip(sources) {
        if app
            .engine
            .extracting_near(&crate::files::relative(root, &src))
        {
            return Err(ApiError::bad_request(crate::msg!(
                "server_api_extracting",
                path = path
            )));
        }
        crate::files::move_within(&src, &dest)
            .await
            .map_err(|e| bad(anyhow::anyhow!("{path}: {e:#}")))?;
        tracing::info!(from = %path, to = %b.to, "moved inside done folder");
    }
    app.engine.events.changed(Topic::Files);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct MkdirBody {
    /// Parent folder, relative to the done folder.
    #[serde(default)]
    path: String,
    name: String,
}

async fn make_folder(
    State(app): State<Arc<App>>,
    Json(b): Json<MkdirBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let root = &app.engine.done_dir();
    let parent = crate::files::resolve(root, &b.path).map_err(bad)?;
    let name = crate::files::valid_name(&b.name).map_err(bad)?;
    let dir = parent.join(name);
    if dir.exists() {
        return Err(ApiError::bad_request(crate::msg!(
            "server_api_alreadyExists",
            name = name
        )));
    }
    tokio::fs::create_dir(&dir).await?;
    app.engine.events.changed(Topic::Files);
    Ok(Json(
        serde_json::json!({ "path": crate::files::relative(root, &dir) }),
    ))
}

async fn list_folders(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<String>>> {
    let root = app.engine.done_dir();
    Ok(Json(
        tokio::task::spawn_blocking(move || crate::files::all_folders(&root)).await?,
    ))
}

// ---- plugins & settings ------------------------------------------------------------

#[derive(Serialize)]
struct PluginList {
    plugins: Vec<Arc<Plugin>>,
    errors: Vec<LoadError>,
}

async fn list_plugins(State(app): State<Arc<App>>) -> Json<PluginList> {
    Json(PluginList {
        plugins: app.engine.plugins.list(),
        errors: app.engine.plugins.errors(),
    })
}

async fn reload_plugins(State(app): State<Arc<App>>) -> Json<PluginList> {
    app.engine.plugins.reload().await;
    app.engine.events.changed(Topic::Plugins);
    list_plugins(State(app)).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    tmp_dir: String,
    done_dir: String,
    plugin_dir: String,
    api_token_set: bool,
    version: &'static str,
    /// A newer version, if there is one and the check is on.
    new_version: Option<String>,
    /// Installed extractors (7-Zip, unrar, unar), best first.
    extractors: Vec<String>,
    /// The solver address from `HAUL_CF_SOLVER`, used while the setting is empty.
    cloudflare_solver_env: Option<String>,
    /// Desktop mode: whether Haul starts at login; `None` on a server.
    autostart: Option<bool>,
    /// Desktop mode: copied links into the Linksammler; `None` on a server.
    clipboard: Option<crate::desktop::clipboard::ClipboardView>,
    /// Desktop mode: the download folder, its default, and whether `HAUL_DONE_DIR` fixes it.
    download_folder: Option<crate::desktop::folder::FolderView>,
}

async fn get_settings(State(app): State<Arc<App>>) -> ApiResult<Json<SettingsView>> {
    let cfg = &app.engine.cfg;
    Ok(Json(SettingsView {
        settings: app.engine.settings(),
        tmp_dir: cfg.tmp_dir.display().to_string(),
        done_dir: app.engine.done_dir().display().to_string(),
        plugin_dir: cfg.user_plugins().display().to_string(),
        api_token_set: db::get_setting(&app.engine.db, "auth.api_token")
            .await?
            .is_some(),
        version: env!("CARGO_PKG_VERSION"),
        new_version: app
            .engine
            .newer
            .get()
            .filter(|_| app.engine.settings().check_version),
        extractors: crate::engine::extract::available_tools()
            .iter()
            .map(|t| t.describe())
            .collect(),
        cloudflare_solver_env: cfg.cf_solver.clone(),
        autostart: crate::desktop::autostart::enabled(&app),
        clipboard: crate::desktop::clipboard::view(&app),
        download_folder: crate::desktop::folder::view(&app),
    }))
}

/// What a program leaves out stays as it is. The default instead would take away the proxy of new
/// packages, for example.
fn changed_settings(
    now: &Settings,
    sent: serde_json::Map<String, serde_json::Value>,
) -> ApiResult<Settings> {
    let serde_json::Value::Object(mut all) = serde_json::to_value(now)? else {
        unreachable!("settings are an object");
    };
    // One after the other: the error of all together does not say which one is wrong.
    for (name, value) in sent {
        all.insert(name.clone(), value);
        serde_json::from_value::<Settings>(all.clone().into()).map_err(|e| {
            let reason = format!("{name}: {e}");
            let message = crate::msg!("server_api_invalidRequest", reason = reason);
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, message)
        })?;
    }
    Ok(serde_json::from_value(all.into())?)
}

async fn put_settings(
    State(app): State<Arc<App>>,
    person: ApiResult<auth::Person>,
    Json(sent): Json<serde_json::Map<String, serde_json::Value>>,
) -> ApiResult<Json<Settings>> {
    let _change = app.engine.settings_change.lock().await;
    let now = app.engine.settings();
    let s = changed_settings(&now, sent)?;
    // Where new packages go out is up to a person, as the proxies themselves (`proxy.rs`).
    if s.default_proxy != now.default_proxy {
        person.as_ref().map_err(Clone::clone)?;
    }
    // The solver gets the cookies of the hosters: a program must not send them elsewhere.
    if person.is_err() && s.cloudflare_solver.trim() != now.cloudflare_solver {
        let message = crate::msg!("server_cloudflare_personOnly");
        return Err(ApiError::new(StatusCode::FORBIDDEN, message));
    }
    // A default that does not exist would fail every package added without a choice.
    app.engine
        .proxy_profile(s.default_proxy)
        .await
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(app.engine.update_settings(s).await?))
}

#[derive(Deserialize)]
struct SpeedSwitch {
    slow: bool,
}

async fn switch_speed(
    State(app): State<Arc<App>>,
    Json(b): Json<SpeedSwitch>,
) -> ApiResult<StatusCode> {
    app.engine.switch_speed(b.slow).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SolverTest {
    address: String,
}

/// **Test** next to the Cloudflare solver: whether it answers at that address.
async fn test_cloudflare_solver(
    State(app): State<Arc<App>>,
    Json(body): Json<SolverTest>,
) -> ApiResult<Json<serde_json::Value>> {
    let client = app.engine.plugins.direct_clients(None).follow;
    match crate::cloudflare::test(&client, &body.address).await {
        Ok(message) => Ok(Json(serde_json::json!({ "ok": true, "message": message }))),
        Err(e) => Ok(Json(
            serde_json::json!({ "ok": false, "message": e.to_string() }),
        )),
    }
}

/// yt-dlp for video sites: its version, and whether it is up to date.
async fn ytdlp_state(State(app): State<Arc<App>>) -> Json<crate::ytdlp::State> {
    Json(app.engine.ytdlp.state())
}

/// **Update now**: updates Haul's copy of yt-dlp (or looks for it again) and returns the result.
async fn ytdlp_update(State(app): State<Arc<App>>) -> Json<crate::ytdlp::State> {
    Json(app.engine.ytdlp.refresh().await)
}

/// The archive password list, apart from the settings form (see `db::ARCHIVE_PASSWORDS`).
#[derive(Serialize, Deserialize)]
struct ArchivePasswords {
    passwords: Vec<String>,
}

async fn get_archive_passwords(State(app): State<Arc<App>>) -> Json<ArchivePasswords> {
    Json(ArchivePasswords {
        passwords: app.engine.archive_passwords().await,
    })
}

async fn put_archive_passwords(
    State(app): State<Arc<App>>,
    Json(body): Json<ArchivePasswords>,
) -> ApiResult<Json<ArchivePasswords>> {
    Ok(Json(ArchivePasswords {
        passwords: app.engine.set_archive_passwords(body.passwords).await?,
    }))
}

// ---- captchas ----------------------------------------------------------------------

async fn list_captchas(State(app): State<Arc<App>>) -> Json<Vec<crate::captcha::CaptchaView>> {
    Json(app.captchas.list())
}

async fn cancel_captcha(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if app.captchas.cancel(&id) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

#[derive(Deserialize)]
struct CaptchaAnswer {
    id: String,
    secret: String,
    token: String,
}

/// 403 with a `reason` when the answer is not taken; older extensions only look at the status.
async fn solve_captcha(State(app): State<Arc<App>>, Json(a): Json<CaptchaAnswer>) -> Response {
    match app.captchas.answer(&a.id, &a.secret, &a.token) {
        Ok(()) => {
            tracing::info!(id = %a.id, "captcha solved in the browser");
            StatusCode::NO_CONTENT.into_response()
        }
        Err(reason) => {
            // Anyone on the network can send this: no more of the id than a real one has, quoted.
            let id: String = a.id.chars().take(16).collect();
            tracing::warn!(?id, ?reason, "captcha answer not taken");
            errors::captcha_refused(reason)
        }
    }
}

async fn captcha_userscript() -> impl IntoResponse {
    (
        [
            (
                axum::http::header::CONTENT_TYPE,
                "text/javascript; charset=utf-8",
            ),
            (axum::http::header::CACHE_CONTROL, "no-cache"),
        ],
        include_str!("captcha.user.js"),
    )
}

#[cfg(test)]
mod error_tests;
#[cfg(test)]
mod files_tests;
