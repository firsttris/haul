//! Reading the packages: all of a view, those of one program, or a single one.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{ApiError, ApiResult, App};
use crate::db::{status, Download, Package};
use crate::engine::package_state::PackageState;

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
    let downloads: Vec<Download> = sqlx::query_as(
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
    Ok(Json(views(&app, packages, downloads)))
}

async fn one(State(app): State<Arc<App>>, Path(id): Path<i64>) -> ApiResult<Json<PackageView>> {
    let mut tx = app.engine.db.begin().await?;
    let package: Vec<Package> = sqlx::query_as("SELECT * FROM packages WHERE id = ?")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    let downloads = sqlx::query_as("SELECT * FROM downloads WHERE package_id = ? ORDER BY id")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let view = views(&app, package, downloads).pop();
    view.map(Json).ok_or_else(ApiError::not_found)
}

fn views(app: &App, packages: Vec<Package>, downloads: Vec<Download>) -> Vec<PackageView> {
    let live = app.engine.live_bytes();
    let mut by_package: HashMap<i64, Vec<Download>> = HashMap::new();
    for mut d in downloads {
        // Not once it is finished: the worker may still be there with older counters.
        if let Some(b) = live.get(&d.id).filter(|_| d.status != status::FINISHED) {
            d.bytes_done = *b as i64;
        }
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
        let (_, list) = get("/packages?view=collector").await;
        assert_eq!(get("/packages/3").await, (200, list[2].clone()));
        let (status, error) = get("/packages/99").await;
        assert_eq!(
            (status, &error["code"]),
            (404, &json!("server_api_notFound"))
        );
        app.engine.shutdown().await;
    }
}
