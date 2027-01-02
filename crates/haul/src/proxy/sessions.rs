//! The sessions accounts have through a proxy profile.

use anyhow::Result;

use crate::db::Db;

/// The encrypted session an account saved through proxy profile `proxy`.
pub async fn stored_session(db: &Db, account: i64, proxy: i64) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT session FROM account_sessions WHERE account_id = ? AND proxy_id = ?",
    )
    .bind(account)
    .bind(proxy)
    .fetch_optional(db)
    .await?)
}

pub async fn store_session(
    db: &Db,
    account: i64,
    proxy: i64,
    encrypted: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO account_sessions(account_id, proxy_id, session) VALUES(?, ?, ?)
         ON CONFLICT(account_id, proxy_id) DO UPDATE SET session = excluded.session",
    )
    .bind(account)
    .bind(proxy)
    .bind(encrypted)
    .execute(db)
    .await
    .map(|_| ())
}
