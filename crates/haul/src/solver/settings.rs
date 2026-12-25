//! The solver's settings: stored apart from the settings form, with the key encrypted like
//! account passwords and never sent back to the UI. `HAUL_CAPTCHA_SOLVER`,
//! `HAUL_CAPTCHA_SOLVER_URL` and `HAUL_CAPTCHA_SOLVER_KEY` are used while no service is chosen
//! in the settings.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use super::presets::{preset, Preset, PRESETS};
use super::{Config, State};
use crate::crypto::SecretBox;
use crate::db::{self, Db};
use crate::util::same_server;

/// Settings key of the stored row.
pub const SETTING: &str = "captcha_solver";

/// OhMyCaptcha had an entry of its own until v0.1.23 and did not solve Turnstile (issue #97). Who
/// set it up keeps it as "another service with the same API", with the kinds it had: its image
/// answers are a description, not the text.
const RETIRED: &str = "ohmycaptcha";
const RETIRED_KINDS: [&str; 3] = ["turnstile", "recaptcha", "hcaptcha"];

fn is_retired(provider: &str) -> bool {
    provider.trim().eq_ignore_ascii_case(RETIRED)
}

fn current(provider: String) -> String {
    if is_retired(&provider) {
        "custom".into()
    } else {
        provider
    }
}

/// The service from the environment.
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub provider: Option<String>,
    pub url: Option<String>,
    pub key: Option<String>,
}

/// As stored; `key` encrypted.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stored {
    provider: String,
    address: String,
    kinds: Vec<String>,
    key: String,
}

/// What the UI sends. `key`: `None` keeps the saved one, `""` removes it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Input {
    pub provider: String,
    pub address: String,
    pub kinds: Vec<String>,
    pub key: Option<String>,
}

/// What the UI sees: never the key itself.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub provider: String,
    pub address: String,
    pub kinds: Vec<String>,
    pub key_set: bool,
    /// The service from the environment, used while `provider` is empty.
    pub env: Option<EnvView>,
    pub presets: &'static [Preset],
    pub state: State,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvView {
    pub provider: String,
    pub address: Option<String>,
    pub key_set: bool,
}

/// `solver:8000` → `http://solver:8000`, without a trailing slash; empty: `None`.
pub fn normalize(address: &str) -> Option<String> {
    let a = address.trim().trim_end_matches('/');
    if a.is_empty() {
        return None;
    }
    Some(if a.contains("://") {
        a.to_string()
    } else {
        format!("http://{a}")
    })
}

/// The service to use: the settings', else the environment's. `None` when it lacks what it
/// needs (a key; an address for a self-hosted one).
fn config(provider: &str, address: &str, key: &str, kinds: Option<&[String]>) -> Option<Config> {
    let preset = preset(provider)?;
    let base = normalize(address).or(preset.base.map(str::to_string))?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let kinds = match kinds {
        Some(k) => preset
            .kinds
            .iter()
            .filter(|p| k.iter().any(|k| k.eq_ignore_ascii_case(p)))
            .map(|p| p.to_string())
            .collect(),
        None => preset.kinds.iter().map(|k| k.to_string()).collect(),
    };
    Some(Config {
        preset,
        base,
        key: key.to_string(),
        kinds,
    })
}

async fn stored(db: &Db) -> Result<Stored> {
    let mut s: Stored = db::get_setting(db, SETTING)
        .await?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    if is_retired(&s.provider) {
        s.kinds
            .retain(|k| RETIRED_KINDS.iter().any(|r| r.eq_ignore_ascii_case(k)));
        s.provider = current(s.provider);
    }
    Ok(s)
}

/// The service from the settings or the environment (there: all kinds it solves).
async fn effective(db: &Db, secrets: &SecretBox, env: &Env) -> Result<Option<Config>> {
    let s = stored(db).await?;
    if !s.provider.is_empty() {
        let key = if s.key.is_empty() {
            String::new()
        } else {
            secrets.decrypt(&s.key)?
        };
        return Ok(config(&s.provider, &s.address, &key, Some(&s.kinds)));
    }
    Ok(env.provider.as_deref().and_then(|p| {
        let retired = is_retired(p).then(|| RETIRED_KINDS.map(String::from));
        config(
            &current(p.to_string()),
            env.url.as_deref().unwrap_or_default(),
            env.key.as_deref().unwrap_or_default(),
            retired.as_ref().map(|k| k.as_slice()),
        )
    }))
}

/// Sets the solver from what is stored; at start and after a change.
pub async fn apply(solver: &super::Solver, db: &Db, secrets: &SecretBox, env: &Env) {
    match effective(db, secrets, env).await {
        Ok(c) => solver.configure(c),
        Err(e) => {
            tracing::warn!("captcha solver settings unreadable: {e:#}");
            solver.configure(None);
        }
    }
}

pub async fn view(solver: &super::Solver, db: &Db, env: &Env) -> Result<View> {
    let s = stored(db).await?;
    Ok(View {
        provider: s.provider,
        address: s.address,
        kinds: s.kinds,
        key_set: !s.key.is_empty(),
        env: env.provider.clone().map(|provider| EnvView {
            provider: current(provider),
            address: env.url.clone(),
            key_set: env.key.as_deref().is_some_and(|k| !k.trim().is_empty()),
        }),
        presets: PRESETS,
        state: solver.state(),
    })
}

pub async fn save(
    solver: &super::Solver,
    db: &Db,
    secrets: &SecretBox,
    env: &Env,
    input: Input,
) -> Result<View> {
    let provider = input.provider.trim().to_ascii_lowercase();
    if !provider.is_empty() && preset(&provider).is_none() {
        return Err(anyhow!("unknown captcha service {provider}"));
    }
    let old = stored(db).await?;
    let key = match input.key {
        // Another service's key would only be refused.
        None if old.provider == provider => {
            let base = |address: &str| {
                let own = preset(&provider).and_then(|p| p.base);
                normalize(address)
                    .or(own.map(String::from))
                    .unwrap_or_default()
            };
            if !old.key.is_empty() && !same_server(&base(&old.address), &base(&input.address)) {
                return Err(anyhow!(crate::msg!("server_solver_keyAgain")));
            }
            old.key
        }
        None => String::new(),
        Some(k) if k.trim().is_empty() => String::new(),
        Some(k) => secrets.encrypt(k.trim())?,
    };
    let s = Stored {
        provider,
        address: input.address.trim().to_string(),
        kinds: input.kinds,
        key,
    };
    db::set_setting(db, SETTING, &serde_json::to_string(&s)?).await?;
    apply(solver, db, secrets, env).await;
    view(solver, db, env).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(
            normalize("solver:8000/").as_deref(),
            Some("http://solver:8000")
        );
        assert_eq!(
            normalize(" https://api.example.com ").as_deref(),
            Some("https://api.example.com")
        );
        assert_eq!(normalize(" "), None);
    }

    #[test]
    fn a_service_needs_its_key_and_address() {
        let kinds = ["image".to_string(), "hcaptcha".to_string()];
        let c = config("2captcha", "", "KEY", Some(&kinds)).unwrap();
        // hCaptcha is not in 2Captcha's docs: left out even when chosen.
        assert_eq!(
            (c.base.as_str(), c.kinds.clone()),
            ("https://api.2captcha.com", vec!["image".to_string()])
        );
        assert!(config("2captcha", "", " ", None).is_none());
        assert!(config("custom", "", "KEY", None).is_none());
        let custom = config("custom", "solver:8000", "KEY", None).unwrap();
        assert_eq!(
            custom.kinds,
            ["turnstile", "recaptcha", "hcaptcha", "image"]
        );
        assert!(config("unknown", "x", "KEY", None).is_none());
    }

    /// The key is stored encrypted and never shown; an empty choice falls back to the
    /// environment.
    #[tokio::test]
    async fn key_stays_secret() {
        let dir = tempfile::tempdir().unwrap();
        let db = db::connect(&dir.path().join("haul.db")).await.unwrap();
        let secrets = SecretBox::new("s3cret");
        let solver = super::super::Solver::new(crate::events::Events::new());
        let env = Env {
            provider: Some("custom".into()),
            url: Some("solver:8000".into()),
            key: Some("ENVKEY".into()),
        };
        apply(&solver, &db, &secrets, &env).await;
        assert_eq!(solver.config().unwrap().base, "http://solver:8000");
        let input = Input {
            provider: "2captcha".into(),
            kinds: vec!["image".into()],
            key: Some(" SECRETKEY ".into()),
            ..Input::default()
        };
        let view = save(&solver, &db, &secrets, &env, input.clone())
            .await
            .unwrap();
        let json = serde_json::to_string(&view).unwrap();
        assert!(view.key_set && !json.contains("SECRETKEY"));
        let row = db::get_setting(&db, SETTING).await.unwrap().unwrap();
        assert!(!row.contains("SECRETKEY"));
        assert_eq!(solver.config().unwrap().key, "SECRETKEY");
        // Saved again without a key: the key stays.
        let keep = Input {
            key: None,
            ..input.clone()
        };
        save(&solver, &db, &secrets, &env, keep).await.unwrap();
        assert_eq!(solver.state().kinds, ["image"]);
        assert_eq!(solver.config().unwrap().key, "SECRETKEY");
        // Never to another server.
        let elsewhere = Input {
            address: "https://other.example".into(),
            key: None,
            ..input.clone()
        };
        assert!(save(&solver, &db, &secrets, &env, elsewhere).await.is_err());
        assert_eq!(solver.config().unwrap().base, "https://api.2captcha.com");
        // No service chosen: the environment's.
        let none = Input {
            provider: String::new(),
            ..input
        };
        save(&solver, &db, &secrets, &env, none).await.unwrap();
        assert_eq!(solver.state().provider, Some("custom"));
        let bad = Input {
            provider: "nope".into(),
            ..Input::default()
        };
        assert!(save(&solver, &db, &secrets, &env, bad).await.is_err());
    }

    /// Set up as OhMyCaptcha before its entry went: goes on as another service, without images.
    #[tokio::test]
    async fn a_retired_service_goes_on_as_custom() {
        let dir = tempfile::tempdir().unwrap();
        let db = db::connect(&dir.path().join("haul.db")).await.unwrap();
        let secrets = SecretBox::new("s3cret");
        let solver = super::super::Solver::new(crate::events::Events::new());
        let env = Env {
            provider: Some("OhMyCaptcha".into()),
            url: Some("omc:8000".into()),
            key: Some("ENVKEY".into()),
        };
        apply(&solver, &db, &secrets, &env).await;
        let c = solver.config().unwrap();
        assert_eq!(
            (c.preset.id, c.base.as_str()),
            ("custom", "http://omc:8000")
        );
        assert_eq!(c.kinds, RETIRED_KINDS);

        let row = Stored {
            provider: RETIRED.into(),
            address: "omc:9000".into(),
            kinds: vec!["hcaptcha".into()],
            key: secrets.encrypt("SAVED").unwrap(),
        };
        db::set_setting(&db, SETTING, &serde_json::to_string(&row).unwrap())
            .await
            .unwrap();
        let v = view(&solver, &db, &env).await.unwrap();
        assert_eq!(v.provider, "custom");
        assert_eq!(v.env.unwrap().provider, "custom");
        // Saved again without entering the key: it stays.
        let input = Input {
            provider: v.provider,
            address: v.address,
            kinds: v.kinds,
            key: None,
        };
        save(&solver, &db, &secrets, &env, input).await.unwrap();
        let c = solver.config().unwrap();
        assert_eq!(
            (c.key.as_str(), c.base.as_str()),
            ("SAVED", "http://omc:9000")
        );
        assert_eq!(c.kinds, ["hcaptcha"]);
    }

    /// OhMyCaptcha never got image captchas, even with `image` in the stored row (the API takes
    /// any kinds): it must not start as `custom`, which has them.
    #[tokio::test]
    async fn a_retired_service_gets_no_images_from_a_stored_row() {
        let dir = tempfile::tempdir().unwrap();
        let db = db::connect(&dir.path().join("haul.db")).await.unwrap();
        let secrets = SecretBox::new("s3cret");
        let solver = super::super::Solver::new(crate::events::Events::new());
        let row = Stored {
            provider: RETIRED.into(),
            address: "omc:9000".into(),
            kinds: vec!["turnstile".into(), "image".into()],
            key: secrets.encrypt("SAVED").unwrap(),
        };
        db::set_setting(&db, SETTING, &serde_json::to_string(&row).unwrap())
            .await
            .unwrap();
        apply(&solver, &db, &secrets, &Env::default()).await;
        assert_eq!(solver.config().unwrap().kinds, ["turnstile"]);
    }
}
