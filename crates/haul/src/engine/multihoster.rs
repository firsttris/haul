//! Multihoster accounts (debrid services such as Debrid-Link): one account downloads links of
//! many hosters. Its plugin lists the hosters in `checkAccount` (`hosts`), stored with the
//! account; a link goes through it when its host is in that list (see `resolve.rs` for the order).

use std::sync::Arc;

use anyhow::Result;

use super::Engine;
use crate::db;
use crate::plugins::{AccountCreds, Plugin};
use crate::proxy::ProxyProfile;
use crate::util::now_ms;

const REFRESH_MS: i64 = 12 * 3600 * 1000;

/// The multihoster accounts for a link: those that can take it now, and the earliest end of a
/// pause (`skip_multihoster`) with its message, when others cover the link but wait.
#[derive(Default)]
pub struct Candidates {
    pub usable: Vec<Candidate>,
    pub paused: Option<(i64, String)>,
}

/// A multihoster account that can take a link, with the domain of its list that matched.
pub struct Candidate {
    pub plugin: Arc<Plugin>,
    pub account: AccountCreds,
    pub domain: String,
}

/// `www.Rapidgator.NET.` → `rapidgator.net`; `None` for what is no domain.
fn normalize(host: &str) -> Option<String> {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let h = h.strip_prefix("www.").unwrap_or(&h).to_string();
    let valid = h.contains('.')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    valid.then_some(h)
}

/// The domains a multihoster's `checkAccount` listed: normalized, sorted, each once.
pub fn normalize_hosts(hosts: &[String]) -> Vec<String> {
    let mut out: Vec<String> = hosts.iter().filter_map(|h| normalize(h)).collect();
    out.sort();
    out.dedup();
    out
}

/// The domains a link may be known under: its own host and the domains of its hoster plugin
/// (`ddl.to` is `ddownload.com`).
pub fn link_domains(url: &str, hoster: Option<&Plugin>) -> Vec<String> {
    let own = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().and_then(normalize));
    let mut out: Vec<String> = own.into_iter().collect();
    for d in hoster.map(|p| p.domains.as_slice()).unwrap_or_default() {
        if let Some(d) = normalize(d) {
            if !out.contains(&d) {
                out.push(d);
            }
        }
    }
    out
}

/// The entry of `hosts` that covers one of `domains`; subdomains count (`a-12.1fichier.com`).
pub fn covering(hosts: &[String], domains: &[String]) -> Option<String> {
    domains.iter().find_map(|d| {
        hosts
            .iter()
            .find(|h| d == *h || d.ends_with(&format!(".{h}")))
            .cloned()
    })
}

impl Engine {
    /// Enabled multihoster accounts whose list covers the link, most traffic first; without
    /// those that said "not now" for this hoster (`skip_multihoster`).
    pub async fn multihoster_accounts(
        self: &Arc<Self>,
        url: &str,
        hoster: Option<&Plugin>,
        proxy: Option<&ProxyProfile>,
    ) -> Result<Candidates> {
        let domains = link_domains(url, hoster);
        if domains.is_empty() {
            return Ok(Candidates::default());
        }
        let rows: Vec<db::Account> = sqlx::query_as(
            "SELECT * FROM accounts WHERE enabled = 1 AND status != 'invalid'
             ORDER BY traffic_left IS NULL, traffic_left DESC, id",
        )
        .fetch_all(&self.db)
        .await?;
        let now = now_ms();
        let mut out = Candidates::default();
        for a in rows {
            let Some(plugin) = self.plugins.get(&a.plugin_id).filter(|p| p.multihoster) else {
                continue;
            };
            // Also when the old list lacks the hoster, or the first check gave none.
            if plugin.has_check_account {
                self.refresh_if_stale(&a, now);
            }
            let Some(domain) = covering(&a.host_list(), &domains) else {
                continue;
            };
            let skip = self
                .multihoster_skips
                .lock()
                .unwrap()
                .get(&(a.id, domain.clone()))
                .filter(|(until, _)| *until > now)
                .cloned();
            if let Some((until, message)) = skip {
                if out.paused.as_ref().is_none_or(|(u, _)| until < *u) {
                    out.paused = Some((until, message));
                }
                continue;
            }
            match self.account_creds(&a, proxy).await {
                Ok(account) => out.usable.push(Candidate {
                    plugin,
                    account,
                    domain,
                }),
                Err(e) => tracing::warn!(account = a.id, "multihoster account: {e:#}"),
            }
        }
        Ok(out)
    }

    /// The list of hosters changes now and then (pyLoad reloads it every 12 hours): an account
    /// last checked longer ago is checked again in the background.
    fn refresh_if_stale(self: &Arc<Self>, a: &db::Account, now: i64) {
        let stale = a.checked_at.is_none_or(|t| now - t > REFRESH_MS);
        if !stale || a.status == "checking" {
            return;
        }
        let (this, id) = (self.clone(), a.id);
        tokio::spawn(async move {
            // Downloads that start together all see the stale account: the first one to mark
            // it `checking` checks it, the others leave it.
            let claimed = sqlx::query(
                "UPDATE accounts SET status = 'checking' WHERE id = ? AND status != 'checking'
                 AND (checked_at IS NULL OR checked_at < ?)",
            )
            .bind(id)
            .bind(now - REFRESH_MS)
            .execute(&this.db)
            .await
            .map(|r| r.rows_affected() == 1);
            let result = match claimed {
                Ok(true) => this.check_account(id).await,
                Ok(false) => Ok(()),
                Err(e) => Err(e.into()),
            };
            if let Err(e) = result {
                tracing::warn!(account = id, "multihoster account check: {e:#}");
            }
        });
    }

    /// The account cannot take links of this hoster for a while (a daily limit for the hoster,
    /// the hoster down at the service): they go elsewhere until then.
    pub fn skip_multihoster(&self, account: i64, domain: &str, secs: u64, message: &str) {
        let until = now_ms() + secs.min(86_400) as i64 * 1000;
        let mut skips = self.multihoster_skips.lock().unwrap();
        let now = now_ms();
        skips.retain(|_, (u, _)| *u > now);
        skips.insert((account, domain.to_string()), (until, message.to_string()));
    }
}

#[cfg(test)]
mod limit_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_normalized() {
        let list = [
            "www.Rapidgator.NET",
            "1fichier.com.",
            "rapidgator.net",
            "",
            "bad host",
        ]
        .map(String::from);
        assert_eq!(normalize_hosts(&list), ["1fichier.com", "rapidgator.net"]);
    }

    #[test]
    fn a_link_is_covered_by_its_domain_or_a_parent() {
        let hosts = normalize_hosts(&["1fichier.com".into(), "rapidgator.net".into()]);
        let d = link_domains("https://www.rapidgator.net/file/abc", None);
        assert_eq!(covering(&hosts, &d).as_deref(), Some("rapidgator.net"));
        let d = link_domains("https://a-12.1fichier.com/c98", None);
        assert_eq!(covering(&hosts, &d).as_deref(), Some("1fichier.com"));
        let d = link_domains("https://notrapidgator.net/x", None);
        assert_eq!(covering(&hosts, &d), None);
        assert!(link_domains("not a link", None).is_empty());
    }
}
