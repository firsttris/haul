//! What is in a backup, read from the database and put back.

use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqliteConnection;

use crate::api::{spawn_account_check, ApiError, ApiResult, App};
use crate::db::{self, Settings};
use crate::engine::Engine;
use crate::events::Topic;
use crate::proxy::ProxyProfile;
use crate::util::now_ms;

/// Rows of `settings` with an encrypted `key`: the captcha service and the notifications.
const WITH_KEY: [&str; 2] = [crate::solver::settings::SETTING, crate::notify::SETTING];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    settings: Value,
    /// By name: the profile has another id elsewhere.
    default_proxy: Option<String>,
    archive_passwords: Vec<String>,
    /// `WITH_KEY`, the key in plain text; `null` if it could not be read.
    services: serde_json::Map<String, Value>,
    proxies: Vec<Proxy>,
    accounts: Vec<Account>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
struct Proxy {
    name: String,
    url: String,
    username: Option<String>,
    password: Option<String>,
}

#[derive(Serialize, Deserialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
struct Account {
    plugin_id: String,
    user: String,
    secret: String,
    enabled: bool,
    /// Missing in backups of older versions.
    #[serde(default)]
    priority: Option<i64>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Restored {
    accounts: usize,
    proxies: usize,
}

impl Content {
    /// With the names of the logins that cannot be read and are left out.
    pub async fn collect(e: &Engine) -> Result<(Self, Vec<String>)> {
        let mut unreadable = Vec::new();
        let mut accounts: Vec<Account> = sqlx::query_as(
            "SELECT plugin_id, user, secret, enabled, priority FROM accounts ORDER BY id",
        )
        .fetch_all(&e.db)
        .await?;
        accounts.retain_mut(|a| match e.secrets.decrypt(&a.secret) {
            Ok(secret) => {
                a.secret = secret;
                true
            }
            Err(_) => {
                unreadable.push(format!("{} {}", a.plugin_id, a.user).trim().to_string());
                false
            }
        });
        let mut proxies: Vec<Proxy> =
            sqlx::query_as("SELECT name, url, username, password FROM proxies ORDER BY id")
                .fetch_all(&e.db)
                .await?;
        proxies.retain_mut(
            |p| match p.password.as_deref().map(|s| e.secrets.decrypt(s)) {
                None => true,
                Some(Ok(password)) => {
                    p.password = Some(password);
                    true
                }
                Some(Err(_)) => {
                    unreadable.push(p.name.clone());
                    false
                }
            },
        );
        let mut services = serde_json::Map::new();
        for name in WITH_KEY {
            let Some(row) = db::get_setting(&e.db, name).await? else {
                continue;
            };
            let mut row: Value = serde_json::from_str(&row).context(name)?;
            let key = row["key"].as_str().unwrap_or_default();
            if !key.is_empty() {
                let Ok(key) = e.secrets.decrypt(key) else {
                    unreadable.push(service_name(name));
                    services.insert(name.into(), Value::Null);
                    continue;
                };
                row["key"] = key.into();
            }
            services.insert(name.into(), row);
        }
        let settings = e.settings();
        let default_proxy = sqlx::query_scalar("SELECT name FROM proxies WHERE id = ?")
            .bind(settings.default_proxy)
            .fetch_optional(&e.db)
            .await?;
        let content = Self {
            settings: serde_json::to_value(&settings)?,
            default_proxy,
            archive_passwords: e.archive_passwords().await,
            services,
            proxies,
            accounts,
        };
        Ok((content, unreadable))
    }

    /// Settings are replaced. Logins and archive passwords are added or updated, never removed: packages in the list
    /// may need the ones that are not in the backup.
    pub async fn restore(self, app: &Arc<App>) -> ApiResult<Restored> {
        let e = &app.engine;
        let mut tx = e.db.begin_with("BEGIN IMMEDIATE").await?;
        for proxy in &self.proxies {
            proxy.restore(e, &mut tx).await?;
        }
        let mut known: Vec<Known> =
            sqlx::query_as("SELECT id, plugin_id, user, secret FROM accounts")
                .fetch_all(&mut *tx)
                .await?;
        // The backup's order replaces the one here; an older backup has none.
        if self.accounts.iter().any(|a| a.priority.is_some()) {
            sqlx::query("UPDATE accounts SET priority = NULL")
                .execute(&mut *tx)
                .await?;
        }
        let mut ids = Vec::new();
        for (account, id) in self.accounts.iter().zip(self.find(e, &mut known)) {
            ids.push(account.restore(e, &mut tx, id).await?);
        }
        for name in WITH_KEY {
            restore_service(e, &mut tx, name, self.services.get(name)).await?;
        }
        let default_proxy: Option<i64> =
            sqlx::query_scalar("SELECT id FROM proxies WHERE name = ?")
                .bind(&self.default_proxy)
                .fetch_optional(&mut *tx)
                .await?;
        // Without it everything new would go out directly, and nobody would notice.
        if let (Some(name), None) = (&self.default_proxy, default_proxy) {
            let message = crate::msg!("server_backup_proxyMissing", name = name);
            return Err(ApiError::bad_request(message));
        }
        tx.commit().await?;

        let mut settings = Settings::parse(&self.settings.to_string());
        settings.default_proxy = default_proxy;
        let change = e.settings_change.lock().await;
        e.update_settings(settings).await?;
        drop(change);
        // Haul adds to the list by itself: what it has found since the backup stays.
        let mut passwords = self.archive_passwords;
        passwords.extend(e.archive_passwords().await);
        e.set_archive_passwords(passwords).await?;
        if let Some(c) = e.plugins.captchas() {
            let env = &e.cfg.captcha_solver;
            crate::solver::settings::apply(&c.solver, &e.db, &e.secrets, env).await;
        }
        for (id, account) in ids.iter().zip(&self.accounts) {
            e.plugins.forget_account(&account.plugin_id, *id);
            if account.enabled {
                spawn_account_check(app, *id);
            }
        }
        e.events.changed(Topic::Accounts);
        tracing::info!("backup restored: {} accounts", ids.len());
        Ok(Restored {
            accounts: ids.len(),
            proxies: self.proxies.len(),
        })
    }

    /// The id of each account that is there already. Two may have the same hoster and user, so the
    /// ones with the same secret are found first, and none is taken twice.
    fn find(&self, e: &Engine, known: &mut Vec<Known>) -> Vec<Option<i64>> {
        let mut take = |a: &Account, same_secret: bool| {
            let found = known.iter().position(|(_, plugin, user, secret)| {
                (plugin, user) == (&a.plugin_id, &a.user)
                    && (!same_secret || e.secrets.decrypt(secret).is_ok_and(|s| s == a.secret))
            });
            found.map(|at| known.remove(at).0)
        };
        let same: Vec<_> = self.accounts.iter().map(|a| take(a, true)).collect();
        let accounts = self.accounts.iter().zip(same);
        // An API key or cookies come without a user name: only the same secret is the same account.
        accounts
            .map(|(a, id)| id.or_else(|| (!a.user.is_empty()).then(|| take(a, false))?))
            .collect()
    }
}

impl Proxy {
    async fn restore(&self, e: &Engine, tx: &mut SqliteConnection) -> Result<()> {
        let (username, password) = (self.username.as_deref(), self.password.as_deref());
        // A backup from an older version may have the login in the address.
        let profile = ProxyProfile::new(0, &self.name, &self.url, username, password)?;
        sqlx::query(
            "INSERT INTO proxies(name, url, username, password, created_at) VALUES(?, ?, ?, ?, ?)
             ON CONFLICT(name) DO UPDATE SET url = excluded.url, username = excluded.username,
                 password = excluded.password",
        )
        .bind(&self.name)
        .bind(&profile.url)
        .bind(&profile.username)
        .bind(
            profile
                .password
                .map(|p| e.secrets.encrypt(&p))
                .transpose()?,
        )
        .bind(now_ms())
        .execute(tx)
        .await?;
        Ok(())
    }
}

/// An account that is there: id, plugin, user, encrypted secret.
type Known = (i64, String, String, String);

impl Account {
    /// `id`: the account that is there already. Returns its id.
    async fn restore(&self, e: &Engine, tx: &mut SqliteConnection, id: Option<i64>) -> Result<i64> {
        let secret = e.secrets.encrypt(&self.secret)?;
        let Some(id) = id else {
            let id = sqlx::query_scalar(
                "INSERT INTO accounts(plugin_id, user, secret, enabled, priority, created_at)
                 VALUES(?, ?, ?, ?, ?, ?) RETURNING id",
            )
            .bind(&self.plugin_id)
            .bind(&self.user)
            .bind(secret)
            .bind(self.enabled)
            .bind(self.priority)
            .bind(now_ms());
            return Ok(id.fetch_one(tx).await?);
        };
        // The old sessions belong to the old login.
        sqlx::query(
            "UPDATE accounts SET secret = ?, enabled = ?, priority = COALESCE(?, priority),
             session = NULL WHERE id = ?",
        )
        .bind(secret)
        .bind(self.enabled)
        .bind(self.priority)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM account_sessions WHERE account_id = ?")
            .bind(id)
            .execute(tx)
            .await?;
        Ok(id)
    }
}

/// For the person who made the backup.
fn service_name(name: &str) -> String {
    match name == crate::notify::SETTING {
        true => crate::msg!("server_backup_notifications"),
        false => crate::msg!("server_backup_captchaService"),
    }
}

/// `row`: `None` if it was not set up, `null` if it could not be read: then it stays as it is.
async fn restore_service(
    e: &Engine,
    tx: &mut SqliteConnection,
    name: &str,
    row: Option<&Value>,
) -> Result<()> {
    let Some(row) = row else {
        sqlx::query("DELETE FROM settings WHERE key = ?")
            .bind(name)
            .execute(tx)
            .await?;
        return Ok(());
    };
    if row.is_null() {
        return Ok(());
    }
    let mut row = row.clone();
    if let Some(key) = row["key"].as_str().filter(|k| !k.is_empty()) {
        row["key"] = e.secrets.encrypt(key)?.into();
    }
    sqlx::query(
        "INSERT INTO settings(key, value) VALUES(?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(name)
    .bind(row.to_string())
    .execute(tx)
    .await?;
    Ok(())
}
