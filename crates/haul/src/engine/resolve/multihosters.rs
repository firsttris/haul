//! The multihosters' part of resolving a link, and why none of them took it.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::super::worker::Failure;
use super::{call, route, wait_for_pause, Route};
use crate::db::Download;
use crate::engine::Engine;
use crate::plugins::{Job, Plugin, PluginError};
use crate::proxy::ProxyProfile;

/// Why no multihoster took the link; both empty when none lists its hoster.
#[derive(Default)]
pub(super) struct Missed {
    /// What the first one said that was asked.
    error: Option<PluginError>,
    /// The earliest time one can be asked again, of those left out and those that named a time
    /// now, with its message.
    paused: Option<(i64, String)>,
}

impl Missed {
    /// Whether a multihoster lists the hoster.
    pub(super) fn any(&self) -> bool {
        self.error.is_some() || self.paused.is_some()
    }

    pub(super) fn reason(self) -> Option<String> {
        let paused = self.paused.map(|(_, message)| message);
        self.error.map(|e| e.message).or(paused)
    }

    /// The wait for the first multihoster that can be asked again, else the refusal.
    pub(super) fn failure(mut self) -> Failure {
        match self.paused.take() {
            Some((until, message)) => wait_for_pause(until, message),
            None => self.asked_first(),
        }
    }

    /// What the first one said that was asked, else the wait for one left out.
    pub(super) fn asked_first(self) -> Failure {
        match (self.error, self.paused) {
            (Some(e), _) => multihoster_failure(e),
            (None, Some((until, message))) => wait_for_pause(until, message),
            (None, None) => Failure::Retry("no multihoster was asked".into()),
        }
    }
}

/// Step 2: the multihosters that list the hoster, one after the other.
pub(super) async fn through_multihoster(
    engine: &Arc<Engine>,
    d: &Download,
    url: &str,
    hoster: Option<&Plugin>,
    proxy: Option<&ProxyProfile>,
    job: &Job<'_>,
    cancel: &CancellationToken,
) -> Result<Result<Route, Missed>, Failure> {
    let candidates = engine.multihoster_accounts(url, hoster, proxy).await?;
    let mut missed = Missed {
        paused: candidates.paused,
        ..Default::default()
    };
    for c in candidates.usable {
        match call(
            engine,
            &c.plugin,
            d,
            url,
            Some(&c.account),
            proxy,
            job,
            cancel,
        )
        .await?
        {
            Ok(r) => {
                tracing::info!(id = d.id, via = %c.plugin.id, "multihoster resolved the link");
                return Ok(Ok(route(engine, &c.plugin, Some(&c.account), proxy, r)));
            }
            // The proxy is down, not the multihoster: no pause for it (that would hold every
            // route), and the next candidate goes through the same dead proxy.
            Err(e) if e.proxy_down => {
                return Err(e.into());
            }
            Err(e) => {
                tracing::info!(
                    id = d.id,
                    via = %c.plugin.id,
                    "multihoster failed: {}",
                    crate::i18n::plain(&e.message)
                );
                if let Some(secs) = e.wait_secs {
                    engine.skip_multihoster(c.account.id, &c.domain, secs, &e.message);
                    let until = crate::util::now_ms() + secs as i64 * 1000;
                    if missed.paused.as_ref().is_none_or(|(t, _)| until < *t) {
                        missed.paused = Some((until, e.message.clone()));
                    }
                }
                missed.error.get_or_insert(e);
            }
        }
    }
    Ok(Err(missed))
}

/// A multihoster's limit holds for the multihoster, not for every download of the hoster.
fn multihoster_failure(mut e: PluginError) -> Failure {
    e.hoster_wide = false;
    e.into()
}
