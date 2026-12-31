//! The order of the packages in the queue: as they were added, until someone moves one.

use std::collections::HashSet;

use anyhow::Result;
use serde::Deserialize;

use super::Engine;
use crate::events::View;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MoveTo {
    First,
    Up,
    Down,
}

/// The queue with the packages in `ids` moved; they keep their order among themselves. One at the
/// end stays there, and so do those right behind it: they do not swap with each other.
fn moved(mut queue: Vec<i64>, ids: &HashSet<i64>, to: MoveTo) -> Vec<i64> {
    match to {
        // Stable: neither the moved ones nor the others change their order.
        MoveTo::First => queue.sort_by_key(|id| !ids.contains(id)),
        MoveTo::Up => {
            for at in 1..queue.len() {
                if ids.contains(&queue[at]) && !ids.contains(&queue[at - 1]) {
                    queue.swap(at - 1, at);
                }
            }
        }
        MoveTo::Down => {
            for at in (1..queue.len()).rev() {
                if ids.contains(&queue[at - 1]) && !ids.contains(&queue[at]) {
                    queue.swap(at - 1, at);
                }
            }
        }
    }
    queue
}

impl Engine {
    /// Like `move_packages`, for one.
    #[cfg(test)]
    pub async fn move_package(&self, id: i64, to: MoveTo) -> Result<bool> {
        self.move_packages(&[id], to).await
    }

    /// Moves packages in the queue; running downloads go on. Returns false if the queue has none
    /// of them (the link grabber has no order to change).
    pub async fn move_packages(&self, ids: &[i64], to: MoveTo) -> Result<bool> {
        let ids: HashSet<i64> = ids.iter().copied().collect();
        // Locked from the start: two moves at once must not end up in the same place.
        let mut tx = self.db.begin_with("BEGIN IMMEDIATE").await?;
        // A place is a number of its own per package, so they can swap theirs.
        let queue: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, COALESCE(position, id) AS place FROM packages WHERE collector = 0 ORDER BY place",
        )
        .fetch_all(&mut *tx)
        .await?;
        let count = queue.iter().filter(|(id, _)| ids.contains(id)).count();
        if count == 0 {
            return Ok(false);
        }
        // Of all packages: one in the link grabber keeps its place when it is started.
        let lowest: i64 = sqlx::query_scalar("SELECT MIN(COALESCE(position, id)) FROM packages")
            .fetch_one(&mut *tx)
            .await?;
        let order = moved(queue.iter().map(|(id, _)| *id).collect(), &ids, to);
        let places: Vec<(i64, i64)> = match to {
            MoveTo::First => order
                .into_iter()
                .take(count)
                .zip(lowest - count as i64..)
                .collect(),
            MoveTo::Up | MoveTo::Down => order
                .into_iter()
                .zip(queue.iter().map(|(_, place)| *place))
                .filter(|new| !queue.contains(new))
                .collect(),
        };
        for (id, place) in places {
            sqlx::query("UPDATE packages SET position = ? WHERE id = ?")
                .bind(place)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        self.events.list_changed(View::Queue);
        self.wake();
        Ok(true)
    }
}
