use serde::Serialize;
use sqlx::FromRow;

/// Another link of the same file as a download, on another hoster (`engine/mirror.rs`).
#[derive(Debug, Clone, Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Mirror {
    pub id: i64,
    #[serde(skip)]
    pub download_id: i64,
    pub url: String,
    pub plugin_id: Option<String>,
    pub online: String,
}
