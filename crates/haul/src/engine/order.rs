//! The order of the packages in the queue: as they were added, until someone moves one.

use anyhow::Result;
use serde::Deserialize;

use super::Engine;
use crate::events::Topic;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MoveTo {
    First,
    Up,
    Down,
}

impl Engine {
    /// Moves a package in the queue; running downloads go on. Returns false if the queue has no
    /// such package (the link grabber has no order to change).
    pub async fn move_package(&self, id: i64, to: MoveTo) -> Result<bool> {
        // Locked from the start: two moves at once must not end up in the same place.
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        // A place is a number of its own per package, so two can swap theirs.
        let queue: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, COALESCE(position, id) AS place FROM packages WHERE collector = 0 ORDER BY place",
        )
        .fetch_all(&mut *tx)
        .await?;
        let Some(at) = queue.iter().position(|(other, _)| *other == id) else {
            return Ok(false);
        };
        let own = queue[at].1;
        // Of all packages: one in the link grabber keeps its place when it is started.
        let lowest: i64 = sqlx::query_scalar("SELECT MIN(COALESCE(position, id)) FROM packages")
            .fetch_one(&mut *tx)
            .await?;
        let other = match to {
            MoveTo::First => None,
            MoveTo::Up => at.checked_sub(1),
            MoveTo::Down => Some(at + 1),
        }
        .and_then(|at| queue.get(at));
        let places = match (to, other) {
            (MoveTo::First, _) if own == lowest => vec![],
            (MoveTo::First, _) => vec![(id, lowest - 1)],
            (_, Some(&(other, place))) => vec![(id, place), (other, own)],
            (_, None) => vec![],
        };
        for (id, place) in places {
            sqlx::query("UPDATE packages SET position = ? WHERE id = ?")
                .bind(place)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        self.events.changed(Topic::Downloads);
        self.wake();
        Ok(true)
    }
}
