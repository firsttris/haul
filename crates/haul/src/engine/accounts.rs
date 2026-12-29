//! Accounts for the plugins: picking one, its session, checking it.

use std::sync::Arc;

use anyhow::Result;

use super::{multihoster, Engine};
use crate::db::{self};
use crate::events::Topic;
use crate::plugins::{AccountCreds, ErrorKind, PluginError};
use crate::proxy::ProxyProfile;
use crate::util::now_ms;

/// Multihoster host lists and accounts without a finite traffic quota are rechecked every 12h.
pub(super) const REFRESH_MS: i64 = 12 * 3600 * 1000;
/// Accounts with a finite traffic quota are rechecked every 30m (matching pyLoad's LOGIN_TIMEOUT).
pub(super) const TRAFFIC_REFRESH_MS: i64 = 30 * 60 * 1000;

pub(super) fn refresh_interval(traffic_left: Option<i64>) -> i64 {
    if traffic_left.is_some() {
        TRAFFIC_REFRESH_MS
    } else {
        REFRESH_MS
    }
}

impl Engine {
    /// The account for a link of the plugin's hoster: free accounts last, before them the ones
    /// known to be out of traffic (a 0 from an old check says nothing any more).
    pub async fn pick_account(
        self: &Arc<Self>,
        plugin_id: &str,
        proxy: Option<&ProxyProfile>,
    ) -> Result<Option<AccountCreds>> {
        let now = now_ms();
        let acc: Option<db::Account> = sqlx::query_as(
            "SELECT * FROM accounts WHERE plugin_id = ? AND enabled = 1 AND status != 'invalid'
             ORDER BY premium IS NOT NULL AND premium = 0,
                      traffic_left IS NOT NULL AND traffic_left <= 0
                        AND checked_at IS NOT NULL AND checked_at > ?,
                      traffic_left IS NULL,
                      traffic_left DESC,
                      id
             LIMIT 1",
        )
        .bind(plugin_id)
        .bind(now - TRAFFIC_REFRESH_MS)
        .fetch_optional(&self.db)
        .await?;
        let Some(a) = acc else {
            return Ok(None);
        };
        let plugin = self.plugins.get(plugin_id);
        if a.checked_at.is_some() && plugin.is_some_and(|p| p.has_check_account) {
            // Only the one that is used: the others say nothing about this link.
            self.refresh_if_stale(&a, now);
        }
        Ok(Some(self.account_creds(&a, proxy).await?))
    }

    /// Rechecks an account in the background when its cached state is stale: every 30 minutes
    /// for accounts with finite `traffic_left`, and every 12 hours otherwise (e.g. multihoster
    /// host lists, matching pyLoad).
    pub(super) fn refresh_if_stale(self: &Arc<Self>, a: &db::Account, now: i64) {
        let interval = refresh_interval(a.traffic_left);
        let stale = a.checked_at.is_none_or(|t| now - t > interval);
        if !stale || a.status == "checking" {
            return;
        }
        let (this, before) = (self.clone(), a.clone());
        let id = a.id;
        tokio::spawn(async move {
            // Downloads that start together all see the stale account: the first one to mark
            // it `checking` checks it, the others leave it.
            let claimed = sqlx::query(
                "UPDATE accounts SET status = 'checking' WHERE id = ? AND status != 'checking'
                 AND (checked_at IS NULL OR checked_at < ?)",
            )
            .bind(id)
            .bind(now - interval)
            .execute(&this.db)
            .await
            .map(|r| r.rows_affected() == 1);
            let result = match claimed {
                Ok(true) => this.run_check(id, Some(&before)).await,
                Ok(false) => Ok(()),
                Err(e) => Err(e.into()),
            };
            if let Err(e) = result {
                tracing::warn!(account = id, "account check: {e:#}");
            }
        });
    }

    /// Decrypts an account for a plugin call and brings back its saved session, so a login
    /// survives restarts (like JD's saved account cookies).
    /// The session is the one of `proxy`: logins through another exit IP are kept apart.
    pub async fn account_creds(
        &self,
        a: &db::Account,
        proxy: Option<&ProxyProfile>,
    ) -> Result<AccountCreds> {
        if !self.plugins.has_session(&a.plugin_id, a.id, proxy) {
            let stored = match proxy {
                None => a.session.clone(),
                Some(p) => crate::proxy::stored_session(&self.db, a.id, p.id).await?,
            };
            if let Some(stored) = &stored {
                let restored = self.secrets.decrypt(stored).and_then(|json| {
                    self.plugins
                        .restore_session(&a.plugin_id, a.id, proxy, &json)
                });
                if let Err(e) = restored {
                    tracing::warn!(account = a.id, "saved session not usable: {e:#}");
                }
            }
        }
        let secret = self.secrets.decrypt(&a.secret)?;
        Ok(AccountCreds::from_account(a, secret))
    }

    /// Persists an account's cookies after a plugin call.
    /// Keeps the download password a plugin call got from the user, or forgets a wrong one.
    pub async fn save_password(&self, id: i64, password: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE downloads SET password = ? WHERE id = ?")
            .bind(password)
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    pub async fn save_session(&self, plugin_id: &str, account: i64, proxy: Option<&ProxyProfile>) {
        let Some(json) = self.plugins.session_json(plugin_id, account, proxy) else {
            return;
        };
        let saved = match self.secrets.encrypt(&json) {
            Ok(enc) => match proxy {
                None => sqlx::query("UPDATE accounts SET session = ? WHERE id = ?")
                    .bind(enc)
                    .bind(account)
                    .execute(&self.db)
                    .await
                    .map(|_| ()),
                Some(p) => crate::proxy::store_session(&self.db, account, p.id, &enc).await,
            },
            Err(e) => {
                tracing::warn!(account, "cannot encrypt session: {e:#}");
                return;
            }
        };
        if let Err(e) = saved {
            tracing::warn!(account, "cannot save session: {e:#}");
        }
    }

    /// An account the hoster rejected during a download or crawl is checked again: the check
    /// marks it invalid if the login really fails, and `pick_account` skips it from then on.
    /// Plugins also use `AccountError` for passing limits, which the check leaves valid.
    pub async fn recheck_rejected_account(&self, account: i64, error: &PluginError) {
        if error.kind != ErrorKind::Account {
            return;
        }
        if let Err(e) = self.check_account(account).await {
            tracing::warn!(account, "account check: {e:#}");
        }
    }

    /// Logs in with an account through its plugin and stores what the hoster says about it.
    pub async fn check_account(&self, id: i64) -> Result<()> {
        self.run_check(id, None).await
    }

    /// `background`: the account as it was before a check nobody asked for. That one asks no
    /// person for a captcha, and when it cannot tell, the account stays as it was.
    async fn run_check(&self, id: i64, background: Option<&db::Account>) -> Result<()> {
        let db = &self.db;
        let Some(acc) = db::get_account(db, id).await? else {
            return Ok(());
        };
        let Some(plugin) = self.plugins.get(&acc.plugin_id) else {
            anyhow::bail!(crate::msg!(
                "server_api_pluginNotLoaded",
                plugin = acc.plugin_id
            ));
        };
        if !plugin.has_check_account {
            return Ok(());
        }
        sqlx::query("UPDATE accounts SET status = 'checking' WHERE id = ?")
            .bind(id)
            .execute(db)
            .await?;
        self.events.changed(Topic::Accounts);
        let creds = self.account_creds(&acc, None).await?;
        let ask = background.is_none();
        let result = self.plugins.check_account(&plugin, &creds, ask).await;
        self.save_session(&plugin.id, acc.id, None).await;
        // A multihoster's list of hosters, kept as it was when the check says nothing about it.
        let hosts = match &result {
            Ok(i) if i.valid && plugin.multihoster => i
                .hosts
                .as_deref()
                .map(|h| serde_json::to_string(&multihoster::normalize_hosts(h)))
                .transpose()?,
            _ => None,
        };
        let (status, premium, traffic, until, error) = match result {
            Ok(i) if i.valid => ("valid", i.premium, i.traffic_left, i.valid_until, i.message),
            Ok(i) => (
                "invalid",
                i.premium,
                None,
                None,
                Some(
                    i.message
                        .unwrap_or_else(|| crate::msg!("server_api_loginFailed")),
                ),
            ),
            Err(e) if e.kind == ErrorKind::Account => {
                ("invalid", None, None, None, Some(e.message))
            }
            // What is known stays: an outage does not make a free account "unknown".
            Err(e) => {
                let (status, error) = match background {
                    Some(before) => {
                        tracing::info!(account = id, "background check: {}", e.message);
                        (before.status.as_str(), before.error.clone())
                    }
                    None => ("error", Some(e.message)),
                };
                // Except an old 0: with the new `checked_at` it would count as just read.
                let traffic = acc.traffic_left.filter(|&t| t > 0);
                (status, acc.premium, traffic, acc.valid_until, error)
            }
        };
        sqlx::query(
            "UPDATE accounts SET status = ?, premium = ?, traffic_left = ?, valid_until = ?, error = ?, checked_at = ?,
             hosts = COALESCE(?, hosts) WHERE id = ?",
        )
        .bind(status)
        .bind(premium)
        .bind(traffic)
        .bind(until)
        .bind(error)
        .bind(now_ms())
        .bind(hosts)
        .bind(id)
        .execute(db)
        .await?;
        self.events.changed(Topic::Accounts);
        Ok(())
    }

    // ---- operations used by the API ------------------------------------------------
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
