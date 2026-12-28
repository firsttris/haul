//! The order in which the multihoster accounts are asked.

use anyhow::Result;

use super::{Account, Db};

/// All accounts in the order multihosters are asked: the user's order, then, for those without
/// a place in it, the most traffic left first.
pub async fn accounts_by_priority(db: &Db) -> Result<Vec<Account>> {
    Ok(sqlx::query_as(
        "SELECT * FROM accounts
         ORDER BY priority IS NULL, priority, traffic_left IS NULL, traffic_left DESC, id",
    )
    .fetch_all(db)
    .await?)
}

/// Gives these accounts the places 1, 2, …; every other account loses its place.
pub async fn set_account_priority(db: &Db, ids: &[i64]) -> Result<()> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE accounts SET priority = NULL")
        .execute(&mut *tx)
        .await?;
    for (place, id) in (1i64..).zip(ids) {
        sqlx::query("UPDATE accounts SET priority = ? WHERE id = ?")
            .bind(place)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
