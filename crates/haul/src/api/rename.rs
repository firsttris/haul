//! `PATCH /downloads/{id}`: another name for a file that is not finished yet.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::delete;
use axum::{Json, Router};
use serde::Deserialize;

use super::{ApiError, ApiResult, App};

#[derive(Deserialize)]
struct Rename {
    /// Without the ending; `null` is the hoster's name again. It must be there.
    #[serde(deserialize_with = "Option::deserialize")]
    name: Option<String>,
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new().route(
        "/downloads/{id}",
        delete(super::delete_download).patch(rename),
    )
}

async fn rename(
    State(app): State<Arc<App>>,
    Path(id): Path<i64>,
    Json(b): Json<Rename>,
) -> ApiResult<StatusCode> {
    let known = app.engine.rename_download(id, b.name.as_deref()).await;
    if !known.map_err(|e| ApiError::bad_request(format!("{e:#}")))? {
        return Err(ApiError::not_found());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use crate::api::error_tests::call;

    #[tokio::test]
    async fn the_route_renames_and_says_why_not() {
        let dir = tempfile::tempdir().unwrap();
        let links =
            r#"{"links":"http://127.0.0.1:1/a8f3.mkv\nhttp://127.0.0.1:1/b.rar","start":true}"#;
        let requests = [
            ("POST", "/links", links),
            ("PATCH", "/downloads/1", r#"{"name":"Holiday"}"#),
            ("GET", "/packages/1", ""),
            ("PATCH", "/downloads/2", r#"{"name":"Holiday"}"#),
            ("PATCH", "/downloads/1", "{}"),
            ("PATCH", "/downloads/1", r#"{"name":null}"#),
            ("GET", "/packages/1", ""),
            ("PATCH", "/downloads/99", r#"{"name":"Holiday"}"#),
        ];
        let answers = call(dir.path(), &requests).await;
        let codes: Vec<u16> = answers.iter().map(|a| a.0).collect();
        assert_eq!(
            codes[1..],
            [204, 200, 400, 422, 204, 200, 404],
            "{answers:#?}"
        );
        let file = &answers[2].1["downloads"][0];
        assert_eq!(
            (&file["name"], &file["newName"]),
            (&"a8f3.mkv".into(), &"Holiday.mkv".into())
        );
        assert_eq!(answers[3].1["code"], "server_rename_archive");
        assert!(answers[6].1["downloads"][0]["newName"].is_null());
    }
}
