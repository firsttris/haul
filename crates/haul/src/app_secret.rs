//! The key for stored account passwords. `APP_SECRET` sets it; without that, Haul makes one on
//! the first start and keeps it in the config folder, readable only by its user.

use std::io::ErrorKind;
use std::path::Path;

use anyhow::{bail, Context, Result};

use crate::config::Config;
use crate::db::Db;
use crate::desktop::paths::write_private;

const FILE: &str = "secret";

/// The stored key, made if there is none. A file that cannot be read is an error, never replaced:
/// the passwords encrypted with it would be lost.
pub fn stored_or_new(config_dir: &Path) -> Result<String> {
    if let Some(secret) = stored(config_dir)? {
        return Ok(secret);
    }
    std::fs::create_dir_all(config_dir)
        .with_context(|| format!("creating {}", config_dir.display()))?;
    let secret = crate::crypto::random_token();
    write_private(&config_dir.join(FILE), &secret)?;
    Ok(secret)
}

/// The key to run with. Refuses the old placeholder on a new installation, and a missing key on one
/// in use: with a new key it could not read its accounts. An update must not stop an installation
/// with the placeholder, that one only gets a warning. Runs before the initial user is created.
pub async fn at_start(cfg: &Config, db: &Db) -> Result<String> {
    let secret = cfg.app_secret.trim();
    if secret.is_empty() {
        if stored(&cfg.config_dir)?.is_none() && in_use(db).await? {
            bail!(
                "APP_SECRET is not set and {} is missing, but this installation was made with one \
                 of them. Set the same value again, or restore the file: the key encrypts the \
                 stored account passwords",
                cfg.config_dir.join(FILE).display()
            );
        }
        return stored_or_new(&cfg.config_dir);
    }
    if is_placeholder(secret) {
        if !in_use(db).await? {
            bail!(
                "APP_SECRET is still the placeholder \"{secret}\"; remove it, Haul then makes its \
                 own, or set a random value (openssl rand -hex 32)"
            );
        }
        tracing::warn!(
            "APP_SECRET is still the placeholder \"{secret}\": anyone with a copy of the database \
             can read the stored passwords. Set a random value (openssl rand -hex 32), then enter \
             the passwords of accounts, proxies and captcha services again"
        );
    }
    Ok(cfg.app_secret.clone())
}

/// `change-me` was the placeholder in the Compose/Quadlet examples: anyone knows the key made
/// from it.
fn is_placeholder(secret: &str) -> bool {
    matches!(
        secret.to_ascii_lowercase().as_str(),
        "change-me" | "changeme"
    )
}

/// A login, or anything encrypted with the key: behind a proxy with single sign-on there is no login.
async fn in_use(db: &Db) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key = 'auth.user')
             OR EXISTS(SELECT 1 FROM accounts)
             OR EXISTS(SELECT 1 FROM proxies WHERE password IS NOT NULL)
             OR EXISTS(SELECT 1 FROM settings WHERE key IN ('captcha_solver', 'notifications')
                 AND CASE WHEN json_valid(value) THEN json_extract(value, '$.key') <> '' END)",
    )
    .fetch_one(db)
    .await?)
}

fn stored(config_dir: &Path) -> Result<Option<String>> {
    let file = config_dir.join(FILE);
    match std::fs::read_to_string(&file) {
        Ok(text) => Ok(Some(text.trim().to_string()).filter(|s| !s.is_empty())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", file.display())),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::config::Defaults;

    async fn start(dir: &Path, secret: &str) -> (Db, Result<String>) {
        let db = crate::db::connect(&dir.join("haul.db")).await.unwrap();
        let mut cfg = Config::from_env_with(Defaults {
            config_dir: dir.to_path_buf(),
            app_secret: Some("replaced below".into()),
            ..Defaults::server()
        })
        .unwrap();
        cfg.app_secret = secret.into();
        let result = at_start(&cfg, &db).await;
        (db, result)
    }

    async fn use_it(db: &Db) {
        crate::db::set_setting(db, "auth.user", "admin")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn without_app_secret_one_is_made_once_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let (db, first) = start(dir.path(), "").await;
        let first = first.unwrap();
        assert_eq!(first.len(), 64);
        let file = std::fs::metadata(dir.path().join(FILE)).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
        use_it(&db).await;
        assert_eq!(start(dir.path(), "").await.1.unwrap(), first);
        // The variable wins over the file
        assert_eq!(start(dir.path(), "0123").await.1.unwrap(), "0123");
    }

    #[tokio::test]
    async fn an_installation_that_lost_app_secret_gets_no_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = start(dir.path(), "0123456789abcdef").await;
        use_it(&db).await;
        let error = start(dir.path(), "").await.1.unwrap_err().to_string();
        assert!(error.contains("APP_SECRET is not set"), "{error}");
        assert!(!dir.path().join(FILE).exists());
    }

    /// Behind a proxy with single sign-on there is no login of Haul's own, and no account is needed.
    #[tokio::test]
    async fn stored_proxy_and_captcha_keys_count_as_in_use_too() {
        let mut new_key_made = Vec::new();
        for stored in [
            "INSERT INTO proxies(name, url, username, password, created_at)
                 VALUES('p', 'http://p:1', 'u', 'encrypted', 0)",
            "INSERT INTO settings(key, value)
                 VALUES('captcha_solver', '{\"provider\":\"2captcha\",\"key\":\"encrypted\"}')",
            "INSERT INTO settings(key, value)
                 VALUES('notifications', '{\"service\":\"telegram\",\"key\":\"encrypted\"}')",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (db, _) = start(dir.path(), "0123456789abcdef").await;
            sqlx::query(stored).execute(&db).await.unwrap();
            if start(dir.path(), "").await.1.is_ok() || dir.path().join(FILE).exists() {
                new_key_made.push(stored);
            }
        }
        assert!(new_key_made.is_empty(), "{new_key_made:#?}");
    }

    /// For example from a backup of the database alone: there never was an `APP_SECRET`.
    #[tokio::test]
    async fn a_lost_key_file_is_named_in_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = start(dir.path(), "").await;
        use_it(&db).await;
        let file = dir.path().join(FILE);
        std::fs::remove_file(&file).unwrap();
        let error = start(dir.path(), "").await.1.unwrap_err().to_string();
        assert!(error.contains(file.to_str().unwrap()), "{error}");
    }

    #[tokio::test]
    async fn the_placeholder_is_refused_only_on_a_new_installation() {
        let dir = tempfile::tempdir().unwrap();
        for placeholder in ["change-me", " CHANGEME "] {
            assert!(start(dir.path(), placeholder).await.1.is_err());
        }
        // Removing it, as the message says, is enough
        let (db, secret) = start(dir.path(), "").await;
        assert!(secret.is_ok());
        use_it(&db).await;
        let kept = start(dir.path(), "change-me").await.1.unwrap();
        assert_eq!(kept, "change-me");
    }

    #[test]
    fn an_unreadable_key_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        // Not UTF-8: unreadable for root too, unlike a file without permissions
        std::fs::write(dir.path().join(FILE), [0xff, 0xfe]).unwrap();
        assert!(stored_or_new(dir.path()).is_err());
        assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), [0xff, 0xfe]);
    }
}
