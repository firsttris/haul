//! Reading the packages: all of a view, those of one program, or a single one.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{ApiError, ApiResult, App};
use crate::db::{status, Download, Mirror, Package, WaitingOn};
use crate::engine::package_state::PackageState;
use crate::engine::HosterRoute;
use crate::util::now_ms;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageView {
    #[serde(flatten)]
    package: Package,
    #[serde(flatten)]
    state: PackageState,
    has_passwords: bool,
    downloads: Vec<Download>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListQuery {
    view: Option<String>,
    /// Only the packages of this program, and of those only the ones with its own id.
    source: Option<String>,
    external_id: Option<String>,
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/packages", get(list))
        .route("/packages/{id}", get(one))
}

async fn list(
    State(app): State<Arc<App>>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Vec<PackageView>>> {
    let collector = q.view.as_deref() == Some("collector");
    // One snapshot: a package and its downloads must fit together for its status.
    let mut tx = app.engine.db.begin().await?;
    let packages: Vec<Package> = sqlx::query_as(
        "SELECT * FROM packages WHERE collector = ?1 AND (?2 IS NULL OR source = ?2)
         AND (?3 IS NULL OR external_id = ?3) ORDER BY COALESCE(position, id)",
    )
    .bind(collector)
    .bind(&q.source)
    .bind(&q.external_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut downloads: Vec<Download> = sqlx::query_as(
        "SELECT d.* FROM downloads d JOIN packages p ON p.id = d.package_id
         WHERE p.collector = ?1 AND (?2 IS NULL OR p.source = ?2)
         AND (?3 IS NULL OR p.external_id = ?3) ORDER BY d.id",
    )
    .bind(collector)
    .bind(&q.source)
    .bind(&q.external_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    attach_mirrors(&app.engine.db, &mut downloads).await?;
    let paid = app.engine.paid_routes().await.unwrap_or_default();
    Ok(Json(views(&app, packages, downloads, &paid)))
}

async fn one(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<Json<PackageView>> {
    let mut tx = app.engine.db.begin().await?;
    let package: Vec<Package> = sqlx::query_as("SELECT * FROM packages WHERE id = ?")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    let mut downloads: Vec<Download> =
        sqlx::query_as("SELECT * FROM downloads WHERE package_id = ? ORDER BY id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    attach_mirrors(&app.engine.db, &mut downloads).await?;
    let paid = app.engine.paid_routes().await.unwrap_or_default();
    let view = views(&app, package, downloads, &paid).pop();
    view.map(Json).ok_or_else(ApiError::not_found)
}

/// The mirrors of the downloads shown, in the order they were added.
async fn attach_mirrors(
    db: &sqlx::SqlitePool,
    downloads: &mut [Download],
) -> Result<(), sqlx::Error> {
    if downloads.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = downloads.iter().map(|d| d.id).collect();
    let rows: Vec<Mirror> = sqlx::query_as(
        "SELECT * FROM download_mirrors WHERE download_id IN (SELECT value FROM json_each(?)) ORDER BY id",
    )
    .bind(serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into()))
    .fetch_all(db)
    .await?;
    let mut by: HashMap<i64, Vec<Mirror>> = HashMap::new();
    for m in rows {
        by.entry(m.download_id).or_default().push(m);
    }
    for d in downloads {
        if let Some(ms) = by.remove(&d.id) {
            d.mirrors = ms;
        }
    }
    Ok(())
}

fn views(
    app: &App,
    packages: Vec<Package>,
    downloads: Vec<Download>,
    paid: &crate::engine::PaidRoutes,
) -> Vec<PackageView> {
    let live = app.engine.live_bytes();
    let now = now_ms();
    let proxy_by_pkg: HashMap<i64, Option<i64>> =
        packages.iter().map(|p| (p.id, p.proxy_id)).collect();
    let mut by_package: HashMap<i64, Vec<Download>> = HashMap::new();
    for mut d in downloads {
        // Not once it is finished: the worker may still be there with older counters.
        if let Some(b) = live.get(&d.id).filter(|_| d.status != status::FINISHED) {
            d.bytes_done = *b as i64;
        }
        d.new_name = d.renamed_to();
        d.waiting_on = waiting_on(
            app,
            &d,
            proxy_by_pkg.get(&d.package_id).copied().flatten(),
            paid,
            now,
        );
        by_package.entry(d.package_id).or_default().push(d);
    }
    packages
        .into_iter()
        .map(|p| {
            let downloads = by_package.remove(&p.id).unwrap_or_default();
            PackageView {
                has_passwords: p.passwords.is_some(),
                state: app.engine.package_state(&p, &downloads),
                package: p,
                downloads,
            }
        })
        .collect()
}

fn waiting_on(
    app: &App,
    d: &Download,
    proxy_id: Option<i64>,
    paid: &crate::engine::PaidRoutes,
    now: i64,
) -> Option<WaitingOn> {
    if d.status != status::QUEUED || d.retry_at.is_some_and(|t| t > now) {
        return None;
    }
    if d.error.as_deref().is_some_and(|e| {
        e.contains("server_download_noRoom") || e.contains("server_download_diskFull")
    }) {
        return None;
    }
    let plugin = app.engine.plugins.get(d.plugin_id.as_deref()?)?;
    if paid.covers(Some(&plugin), &d.url) {
        return None;
    }
    let has_open_mirror = d.mirrors.iter().any(|m| {
        if m.online == "offline" {
            return false;
        }
        let mp = m
            .plugin_id
            .as_deref()
            .and_then(|id| app.engine.plugins.get(id));
        let Some(mp) = mp else { return true };
        if paid.covers(Some(&mp), &m.url) {
            return true;
        }
        let route = HosterRoute {
            hoster: mp.id.clone(),
            proxy_id,
        };
        app.engine
            .transfer_holds
            .blocking_for(&route, mp.max_free_downloads, now)
            .is_none()
    });
    if has_open_mirror {
        return None;
    }
    let route = HosterRoute {
        hoster: plugin.id.clone(),
        proxy_id,
    };
    let block = app
        .engine
        .transfer_holds
        .blocking_for(&route, plugin.max_free_downloads, now)?;
    Some(WaitingOn {
        download_id: block.download_id,
        hoster: plugin.name.clone(),
        retry_at: block.retry_at,
    })
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use crate::engine::AddLinks;

    /// A program follows what it added without reading everything else each time.
    #[tokio::test]
    async fn a_program_finds_its_packages() {
        let dir = tempfile::tempdir().unwrap();
        let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
        let token = crate::crypto::sha256_hex("program");
        crate::db::set_setting(&app.engine.db, "auth.api_token", &token)
            .await
            .unwrap();
        for (source, external_id) in [
            (Some("quasarr"), Some("a b&c")),
            (Some("quasarr"), Some("2")),
            (Some("other"), Some("2")),
            (None, None),
        ] {
            let links = AddLinks {
                links: "http://127.0.0.1:1/a.bin http://127.0.0.1:1/b.bin".into(),
                source: source.map(str::to_string),
                external_id: external_id.map(str::to_string),
                ..Default::default()
            };
            app.engine.add_links(links).await.unwrap();
        }
        let router = crate::api::router(app.clone());
        let get = async |uri: &str| -> (u16, Value) {
            let req = Request::get(uri).header("authorization", "Bearer program");
            let req = req.body(Body::empty()).unwrap();
            let resp = router.clone().oneshot(req).await.unwrap();
            let status = resp.status().as_u16();
            let body = axum::body::to_bytes(resp.into_body(), 1 << 20).await;
            (status, serde_json::from_slice(&body.unwrap()).unwrap())
        };
        let ids = async |query: &str| -> Vec<i64> {
            let (_, list) = get(&format!("/packages?view=collector{query}")).await;
            let list = list.as_array().unwrap().iter();
            list.map(|p| {
                assert_eq!(p["downloads"].as_array().unwrap().len(), 2, "{p}");
                p["id"].as_i64().unwrap()
            })
            .collect()
        };
        assert_eq!(ids("").await, [1, 2, 3, 4]);
        assert_eq!(ids("&source=quasarr").await, [1, 2]);
        assert_eq!(ids("&source=quasarr&externalId=a%20b%26c").await, [1]);
        assert_eq!(ids("&externalId=2").await, [2, 3]);
        assert!(ids("&source=nobody").await.is_empty());

        // One package reads as it does in the list, in the link grabber too
        // (once every link is checked: the check's error could come between the two reads)
        let checked = async || {
            let (_, list) = get("/packages?view=collector").await;
            let mut packages = list.as_array().unwrap().iter();
            packages.all(|p| {
                let mut downloads = p["downloads"].as_array().unwrap().iter();
                downloads.all(|d| d["error"].is_string())
            })
        };
        let wait = async {
            while !checked().await {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), wait)
            .await
            .expect("the links are checked");
        let (_, list) = get("/packages?view=collector").await;
        assert_eq!(get("/packages/3").await, (200, list[2].clone()));
        let (status, error) = get("/packages/99").await;
        assert_eq!(
            (status, &error["code"]),
            (404, &json!("server_api_notFound"))
        );
        app.engine.shutdown().await;
    }

    /// The list and the single package both carry a download's mirrors.
    #[tokio::test]
    async fn a_download_shows_its_mirrors() {
        let dir = tempfile::tempdir().unwrap();
        let app = crate::auth::tests::app_from(dir.path(), |_| {}).await;
        let token = crate::crypto::sha256_hex("program");
        crate::db::set_setting(&app.engine.db, "auth.api_token", &token)
            .await
            .unwrap();
        sqlx::raw_sql(
            "INSERT INTO packages(id, name, target_dir, collector, created_at) VALUES (1, 'P', 'P', 1, 0);
             INSERT INTO downloads(id, package_id, url, status, name, created_at)
             VALUES (1, 1, 'https://a.test/f/1', 'collected', 'f.bin', 0);
             INSERT INTO download_mirrors(download_id, url, plugin_id, online)
             VALUES (1, 'https://b.test/f/1', 'b', 'online');",
        )
        .execute(&app.engine.db)
        .await
        .unwrap();
        let router = crate::api::router(app.clone());
        for uri in ["/packages/1", "/packages?view=collector"] {
            let req = Request::get(uri)
                .header("authorization", "Bearer program")
                .body(Body::empty())
                .unwrap();
            let resp = router.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), 200);
            let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap();
            let json: Value = serde_json::from_slice(&body).unwrap();
            let package = if uri.ends_with("/1") {
                json
            } else {
                json[0].clone()
            };
            let mirror = &package["downloads"][0]["mirrors"][0];
            assert_eq!(mirror["url"], "https://b.test/f/1");
            assert_eq!(mirror["pluginId"], "b");
            assert_eq!(mirror["online"], "online");
            assert!(mirror.get("downloadId").is_none(), "{mirror}");
        }
        app.engine.shutdown().await;
    }
}
