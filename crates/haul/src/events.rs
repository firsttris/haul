use std::convert::Infallible;
use std::future::Future;
use std::time::Duration;

use axum::http::{header, HeaderName};
use axum::response::sse::{self, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tokio::sync::broadcast;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

/// Everything the UI needs to stay current. Sent as Server-Sent Events.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    /// Rows changed; the UI refetches the affected lists.
    #[serde(rename_all = "camelCase")]
    Changed {
        topic: Topic,
        /// Of `downloads`: the only list that changed; absent when it may be both.
        #[serde(skip_serializing_if = "Option::is_none")]
        view: Option<View>,
    },
    /// Live byte counters of running downloads, sent about once a second.
    #[serde(rename_all = "camelCase")]
    Progress {
        items: Vec<ProgressItem>,
        total_speed: u64,
        /// Packages being extracted and their percentage.
        extract: Vec<ExtractProgress>,
    },
    /// Desktop mode: links taken from the clipboard into the Linksammler, for a short note.
    #[serde(rename_all = "camelCase")]
    Clipboard { links: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Topic {
    Downloads,
    Accounts,
    Plugins,
    Settings,
    /// Contents of the done folder.
    Files,
    /// Captchas waiting for the user.
    Captchas,
    /// Post-processing scripts: their choices or a run that ended.
    Scripts,
}

/// The two lists of `/api/packages`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum View {
    Queue,
    /// The Linksammler.
    Collector,
}

impl View {
    pub fn of(collector: bool) -> Self {
        if collector {
            View::Collector
        } else {
            View::Queue
        }
    }
}

impl Topic {
    const ALL: [Topic; 7] = [
        Topic::Downloads,
        Topic::Accounts,
        Topic::Plugins,
        Topic::Settings,
        Topic::Files,
        Topic::Captchas,
        Topic::Scripts,
    ];
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressItem {
    pub id: i64,
    pub bytes_done: u64,
    pub size: Option<u64>,
    /// Bytes per second, averaged over the last few seconds.
    pub speed: u64,
    /// After the last byte: `hashWait` (waiting for its turn) or `hashing`; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractProgress {
    /// Folder being extracted, relative to the done folder.
    pub path: String,
    pub package_id: Option<i64>,
    pub percent: u8,
}

#[derive(Clone)]
pub struct Events {
    tx: broadcast::Sender<Event>,
}

impl Events {
    pub fn new() -> Self {
        Self {
            tx: broadcast::channel(256).0,
        }
    }

    pub fn send(&self, e: Event) {
        let _ = self.tx.send(e);
    }

    pub fn changed(&self, topic: Topic) {
        self.send(Event::Changed { topic, view: None });
    }

    /// Downloads changed that are surely all in this list: a client that shows the other one has
    /// nothing to fetch.
    pub fn list_changed(&self, view: View) {
        self.send(Event::Changed {
            topic: Topic::Downloads,
            view: Some(view),
        });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }
}

/// Size of the comment that opens the stream, more than the usual 1 KiB a proxy collects before
/// it decides about compression.
const OPENING_BYTES: usize = 2048;

/// The events as Server-Sent Events. A reverse proxy may hold the response back until its first
/// bytes; with nothing to report that was the first keep-alive after 15 s, and the UI said
/// "disconnected" until then. So the stream opens with a comment, which clients ignore.
/// It ends with `stop`, the end of the server or of the login.
pub fn stream(
    rx: broadcast::Receiver<Event>,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Response {
    let opening = sse::Event::default().comment(" ".repeat(OPENING_BYTES));
    let events = BroadcastStream::new(rx).map(|msg| match msg {
        Ok(e) => vec![e],
        // A slow client missed events: tell it to refetch everything.
        Err(BroadcastStreamRecvError::Lagged(_)) => Topic::ALL
            .map(|topic| Event::Changed { topic, view: None })
            .to_vec(),
    });
    let events = futures::StreamExt::flat_map(events, tokio_stream::iter)
        .map(|e| sse::Event::default().json_data(&e).unwrap_or_default());
    let all = tokio_stream::once(opening)
        .chain(events)
        .map(Ok::<_, Infallible>);
    let all = futures::StreamExt::take_until(all, stop);
    (
        // For the proxies on the way: do not compress or collect the events
        [
            (header::CACHE_CONTROL, "no-cache, no-transform"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Sse::new(all).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without an event, long before the first keep-alive.
    #[tokio::test]
    async fn the_stream_opens_at_once() {
        let events = Events::new();
        let resp = stream(events.subscribe(), std::future::pending());
        assert_eq!(resp.headers()["content-type"], "text/event-stream");
        assert_eq!(resp.headers()["cache-control"], "no-cache, no-transform");
        assert_eq!(resp.headers()["x-accel-buffering"], "no");

        let mut body = resp.into_body().into_data_stream();
        let wait = Duration::from_secs(2);
        let first = tokio::time::timeout(wait, body.next()).await;
        let first = first.expect("nothing sent").unwrap().unwrap();
        assert!(first.starts_with(b":") && first.len() > OPENING_BYTES);

        events.changed(Topic::Downloads);
        let next = tokio::time::timeout(wait, body.next()).await;
        let next = next.expect("no event").unwrap().unwrap();
        assert_eq!(
            &next[..],
            b"data: {\"type\":\"changed\",\"topic\":\"downloads\"}\n\n"
        );

        // Clients that do not know the view find the topic as before.
        events.list_changed(View::Queue);
        let next = tokio::time::timeout(wait, body.next()).await;
        let next = next.expect("no event").unwrap().unwrap();
        assert_eq!(
            &next[..],
            b"data: {\"type\":\"changed\",\"topic\":\"downloads\",\"view\":\"queue\"}\n\n"
        );
    }

    /// Any of the events it missed may have been about any list.
    #[tokio::test]
    async fn a_client_that_missed_events_asks_for_every_list() {
        let events = Events::new();
        let rx = events.subscribe();
        for _ in 0..300 {
            events.changed(Topic::Files);
        }
        let mut body = stream(rx, std::future::pending())
            .into_body()
            .into_data_stream();
        let mut sent = String::new();
        while !sent.contains("scripts") {
            let next = tokio::time::timeout(Duration::from_secs(2), body.next()).await;
            let next = next.expect("not every topic").unwrap().unwrap();
            sent.push_str(std::str::from_utf8(&next).unwrap());
        }
        for topic in [
            "downloads",
            "accounts",
            "plugins",
            "settings",
            "files",
            "captchas",
            "scripts",
        ] {
            assert!(sent.contains(&format!(r#""topic":"{topic}""#)), "{topic}");
        }
    }
}
