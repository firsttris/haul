//! The links of a file: the download's own and its mirrors.

use super::super::worker::Failure;
use super::{wait_for_pause, Route};
use crate::db::{Download, Mirror};
use crate::engine::Engine;

/// A link of the download or one of its mirrors.
pub(super) struct Link {
    pub(super) url: String,
    mirror: Option<Mirror>,
}

impl Link {
    fn plugin_id(&self, engine: &Engine) -> Option<String> {
        engine.plugins.find_for(&self.url).map(|p| p.id.clone())
    }

    /// The rest of the wait for the link's hoster, if that one is at its limit.
    pub(super) fn hoster_wait(&self, engine: &Engine) -> Option<Failure> {
        let (until, message) = engine.hoster_wait(&self.plugin_id(engine)?)?;
        Some(wait_for_pause(until, message))
    }

    /// A limit of the hoster holds for this link's hoster, whichever link the download shows.
    pub(super) fn keep_wait(&self, engine: &Engine, f: Failure) -> Failure {
        let Failure::HosterWait(message, secs) = f else {
            return f;
        };
        if let Some(plugin) = self.plugin_id(engine) {
            let until = crate::util::now_ms() + secs as i64 * 1000;
            engine.set_hoster_wait(&plugin, until, &message);
        }
        Failure::Wait(message, secs)
    }
}

/// The download's own link first, then its mirrors that are not known offline; without those that
/// resolved before but did not load the file.
pub(super) async fn links(engine: &Engine, d: &Download) -> Result<Vec<Link>, Failure> {
    let own = Link {
        url: d.url.clone(),
        mirror: None,
    };
    let mirrors = crate::engine::mirror::of(engine, d.id)
        .await?
        .into_iter()
        .filter(|m| m.online != "offline")
        .map(|m| Link {
            url: m.url.clone(),
            mirror: Some(m),
        });
    let failed = engine.mirrors.tries.start(d.id);
    let all = std::iter::once(own).chain(mirrors);
    Ok(all.filter(|l| !failed.contains(&l.url)).collect())
}

/// A mirror that resolved becomes the download's link.
pub(super) async fn routed(
    engine: &Engine,
    d: &mut Download,
    link: Link,
    route: Route,
    paid: bool,
) -> Result<Route, Failure> {
    if let Some(m) = link.mirror {
        tracing::info!(
            id = d.id,
            hoster = m.plugin_id.as_deref().unwrap_or("direct"),
            "using mirror"
        );
        crate::engine::mirror::promote(engine, d, m).await?;
    }
    engine.mirrors.tries.resolved(d.id, &d.url, paid);
    Ok(route)
}
