//! Whether there is a newer version of Haul: asked once a day, only shown, never installed.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::{Client, ClientBuilder};

use crate::engine::Engine;
use crate::events::Topic;

/// Leads to the page of the latest release, whose address ends in its tag. Unlike GitHub's API
/// it has no limit per IP address.
const LATEST: &str = "https://github.com/firsttris/haul/releases/latest";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failure, and to notice that the check was switched on.
const AGAIN: Duration = Duration::from_secs(60 * 60);

/// The version that is newer than this one, if there is one.
#[derive(Default)]
pub struct Newer(Mutex<Option<String>>);

impl Newer {
    pub fn get(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub fn set(&self, version: &str) {
        *self.0.lock().unwrap() = Some(version.into());
    }
}

pub async fn watch(engine: Arc<Engine>) {
    loop {
        let wait = match engine.settings().check_version {
            true => check(&engine, LATEST).await,
            false => AGAIN,
        };
        tokio::time::sleep(wait).await;
    }
}

/// For what Haul asks on its own behalf. It keeps no cookies, unlike the client of the downloads:
/// GitHub's would tell this installation from others for a year.
pub fn own_client() -> Client {
    own_client_builder().build().expect("HTTP client")
}

pub fn own_client_builder() -> ClientBuilder {
    Client::builder().user_agent(concat!("Haul/", env!("CARGO_PKG_VERSION")))
}

/// Asks once; returns how long to wait for the next time.
async fn check(engine: &Engine, url: &str) -> Duration {
    let latest = match latest(&own_client(), url).await {
        Ok(latest) => latest,
        Err(e) => {
            tracing::debug!("looking for a new version: {e:#}");
            return AGAIN;
        }
    };
    let newer = (number(&latest) > number(env!("CARGO_PKG_VERSION"))).then_some(latest);
    let before = std::mem::replace(&mut *engine.newer.0.lock().unwrap(), newer.clone());
    if before != newer {
        tracing::info!(version = ?newer, "new version of Haul");
        engine.events.changed(Topic::Settings);
    }
    DAY
}

/// The version of the latest release, without the `v` of its tag.
async fn latest(client: &Client, url: &str) -> Result<String> {
    let answer = client
        .head(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?;
    let tag = answer.url().path().rsplit('/').next().unwrap_or_default();
    let version = tag.strip_prefix('v').unwrap_or(tag);
    number(version).with_context(|| format!("no version in {}", answer.url()))?;
    Ok(version.to_string())
}

/// `1.10.2` as numbers, so it counts as newer than `1.9.0`.
fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.split('.').map(|n| n.parse().ok()).collect();
    parts?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use axum::extract::{Request, State};
    use axum::http::HeaderValue;
    use axum::response::{IntoResponse, Redirect};
    use axum::routing::get;
    use axum::Router;

    use super::*;
    use crate::engine::engine_tests::engine_with;
    use crate::plugins::PluginManager;

    /// Answers like GitHub: `/<tag>/latest` leads to the page of that tag.
    async fn releases() -> String {
        let router = Router::new()
            .route(
                "/{tag}/latest",
                get(
                    |axum::extract::Path(tag): axum::extract::Path<String>| async move {
                        Redirect::temporary(&format!("/releases/tag/{tag}"))
                    },
                ),
            )
            .route("/releases/tag/{tag}", get(|| async { "notes" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        base
    }

    #[tokio::test]
    async fn only_a_newer_version_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        let base = releases().await;
        let current = concat!("v", env!("CARGO_PKG_VERSION"));
        for (tag, wait, newer) in [
            (current, DAY, None),
            ("v0.0.9", DAY, None),
            ("v999.0.1", DAY, Some("999.0.1")),
            // Not an answer: what is known stays, and the next try is soon.
            ("nonsense", AGAIN, Some("999.0.1")),
            ("missing/x", AGAIN, Some("999.0.1")),
            // Taken back.
            (current, DAY, None),
        ] {
            assert_eq!(
                check(&e, &format!("{base}/{tag}/latest")).await,
                wait,
                "{tag}"
            );
            assert_eq!(e.newer.get().as_deref(), newer, "{tag}");
        }
        e.shutdown().await;
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(number("0.10.0") > number("0.9.12"));
        assert!(number("1.0.0") > number("0.99.99"));
        for no_version in ["", "latest", "1.2", "1.2.3.4", "1.2.3-rc1"] {
            assert_eq!(number(no_version), None, "{no_version}");
        }
    }

    /// GitHub sets a lasting id: neither the next check nor a download from there sends it back.
    #[tokio::test]
    async fn no_cookie_goes_back() {
        type Cookies = Arc<Mutex<Vec<Option<HeaderValue>>>>;
        async fn answer(State(seen): State<Cookies>, req: Request) -> impl IntoResponse {
            let cookie = req.headers().get("cookie").cloned();
            seen.lock().unwrap().push(cookie);
            [("set-cookie", "_octo=GH1.1.1; path=/; SameSite=Lax")]
        }
        let seen = Cookies::default();
        let router = axum::Router::new()
            .fallback(answer)
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/tag/v0.0.1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        assert_eq!(check(&e, &url).await, DAY);
        assert_eq!(check(&e, &url).await, DAY);
        let download = e.plugins.direct_clients(None).follow.get(&url);
        download.send().await.unwrap();
        assert_eq!(*seen.lock().unwrap(), [None, None, None]);
        e.shutdown().await;
    }

    #[tokio::test]
    async fn offline_it_tries_again_sooner() {
        let dir = tempfile::tempdir().unwrap();
        let e = engine_with(dir.path(), PluginManager::new(vec![], None)).await;
        assert_eq!(check(&e, "http://127.0.0.1:1/latest").await, AGAIN);
        assert_eq!(e.newer.get(), None);
        e.shutdown().await;
    }
}
