//! The settings of the notifications: stored apart from the settings form, with the token
//! encrypted like account passwords and never sent back to the UI.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use url::Url;

use super::Kind;
use crate::crypto::SecretBox;
use crate::db::{self, Db};

/// Settings key of the stored row.
pub const SETTING: &str = "notifications";

/// As stored; `key` encrypted.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stored {
    /// `ntfy`, `telegram` or empty: off.
    service: String,
    /// ntfy: the topic's address, `https://ntfy.sh/my-topic`.
    address: String,
    /// Telegram: the chat's id.
    chat: String,
    kinds: Vec<String>,
    /// Where a tap leads: Haul's address as the phone reaches it.
    link: String,
    lang: String,
    key: String,
}

/// What the UI sends. `key`: `None` keeps the saved one, `""` removes it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Input {
    pub service: String,
    pub address: String,
    pub chat: String,
    pub kinds: Vec<String>,
    pub link: String,
    pub lang: String,
    pub key: Option<String>,
}

/// What the UI sees: never the key itself.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    service: String,
    address: String,
    chat: String,
    kinds: Vec<String>,
    link: String,
    key_set: bool,
    /// Why the last message could not be sent.
    pub error: Option<String>,
}

pub enum Service {
    Ntfy { server: String, topic: String },
    Telegram { chat: String },
}

/// What is needed to send a message.
pub struct Config {
    pub service: Service,
    kinds: Vec<String>,
    pub link: String,
    pub lang: String,
    pub key: String,
    /// As stored, to tell whether they are still the same.
    pub row: String,
}

impl Config {
    pub fn wants(&self, kind: Kind) -> bool {
        self.kinds.iter().any(|k| k == kind.name())
    }
}

/// `https://ntfy.sh/my-topic` → the server's address and the topic.
fn ntfy(address: &str) -> Option<Service> {
    let url = Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    // It is stored readable: a login belongs into the token.
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let (path, topic) = url.path().rsplit_once('/')?;
    let topic = topic.to_string();
    let path = format!("{path}/");
    let mut server = url.clone();
    server.set_path(&path);
    server.set_query(None);
    server.set_fragment(None);
    (!topic.is_empty()).then(|| Service::Ntfy {
        server: server.to_string(),
        topic,
    })
}

fn service(s: &Stored) -> Result<Option<Service>> {
    Ok(Some(match s.service.as_str() {
        "" => return Ok(None),
        "ntfy" => ntfy(&s.address).ok_or_else(|| anyhow!(crate::msg!("server_notify_address")))?,
        "telegram" if s.key.is_empty() || s.chat.is_empty() => {
            bail!(crate::msg!("server_notify_telegram"))
        }
        "telegram" => Service::Telegram {
            chat: s.chat.clone(),
        },
        other => bail!("unknown service {other}"),
    }))
}

pub async fn row(db: &Db) -> Result<String> {
    Ok(db::get_setting(db, SETTING).await?.unwrap_or_default())
}

async fn stored(db: &Db) -> Result<Stored> {
    Ok(serde_json::from_str(&row(db).await?).unwrap_or_default())
}

/// `None` while they are off.
pub async fn load(db: &Db, secrets: &SecretBox) -> Result<Option<Config>> {
    let row = row(db).await?;
    let s: Stored = serde_json::from_str(&row).unwrap_or_default();
    let Some(service) = service(&s)? else {
        return Ok(None);
    };
    let key = match s.key.is_empty() {
        true => String::new(),
        false => secrets.decrypt(&s.key)?,
    };
    Ok(Some(Config {
        service,
        kinds: s.kinds,
        link: s.link,
        lang: s.lang,
        key,
        row,
    }))
}

pub async fn view(db: &Db) -> Result<View> {
    let s = stored(db).await?;
    Ok(View {
        service: s.service,
        address: s.address,
        chat: s.chat,
        kinds: s.kinds,
        link: s.link,
        key_set: !s.key.is_empty(),
        error: None,
    })
}

/// Whether the saved token may go on with the new settings: only to the server it was for.
fn same_receiver(old: &Stored, new: &Stored) -> bool {
    let origin = |s: &Stored| Url::parse(&s.address).ok().map(|url| url.origin());
    old.service == new.service && (new.service != "ntfy" || origin(old) == origin(new))
}

pub async fn save(db: &Db, secrets: &SecretBox, input: Input) -> Result<()> {
    let link = input.link.trim();
    let web = |url: Url| matches!(url.scheme(), "http" | "https");
    if !link.is_empty() && !Url::parse(link).is_ok_and(web) {
        bail!(crate::msg!("server_notify_link"));
    }
    let known = |k: &String| Kind::ALL.iter().any(|kind| kind.name() == k);
    let mut new = Stored {
        service: input.service,
        address: input.address.trim().to_string(),
        chat: input.chat.trim().to_string(),
        kinds: input.kinds.into_iter().filter(known).collect(),
        link: link.to_string(),
        lang: input.lang,
        key: String::new(),
    };
    let old = stored(db).await?;
    new.key = match input.key.as_deref().map(str::trim) {
        None if same_receiver(&old, &new) => old.key,
        None | Some("") => String::new(),
        Some(key) => secrets.encrypt(key)?,
    };
    if service(&new)?.is_some() && new.kinds.is_empty() {
        bail!(crate::msg!("server_notify_kinds"));
    }
    db::set_setting(db, SETTING, &serde_json::to_string(&new)?).await
}
