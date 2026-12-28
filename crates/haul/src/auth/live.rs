//! What a request was allowed in with, for an answer that goes on for hours: the live events end
//! with their login.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast::Receiver;

use super::{session_valid, token_valid};
use crate::api::App;
use crate::events::{Event, Topic};
use crate::util::now_ms;

/// How long after its time a session's events may go on.
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// Whether the session with this hash still counts: not logged out, not ended by a new password.
pub async fn session_alive(app: &App, hash: &str) -> bool {
    sqlx::query_scalar::<_, i64>("SELECT 1 FROM sessions WHERE token_hash = ? AND expires_at > ?")
        .bind(hash)
        .bind(now_ms())
        .fetch_optional(&app.engine.db)
        .await
        .is_ok_and(|found| found.is_some())
}

#[derive(Clone)]
pub enum Login {
    Session(String),
    Token(String),
    /// By the reverse proxy: only it knows when that ends.
    Proxy,
}

impl Login {
    async fn valid(&self, app: &App) -> bool {
        match self {
            Self::Session(session) => session_valid(app, session).await,
            Self::Token(token) => token_valid(app, token).await,
            Self::Proxy => true,
        }
    }

    /// Resolves once it does not count any more: logged out, a new password, a token that was
    /// removed or replaced (all of them report changed settings), or its time is over.
    pub async fn ended(self, app: Arc<App>) {
        let mut events = app.engine.events.subscribe();
        while self.valid(&app).await {
            let _ = tokio::time::timeout(LOOK_EVERY, settings_changed(&mut events)).await;
        }
    }
}

async fn settings_changed(events: &mut Receiver<Event>) {
    // An error: some were missed, so it may have been among them
    while let Ok(event) = events.recv().await {
        let topic = Topic::Settings;
        if matches!(event, Event::Changed { topic: t, .. } if t == topic) {
            return;
        }
    }
}
