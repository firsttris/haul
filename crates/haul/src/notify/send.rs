//! One message to the service that is set.

use std::time::Duration;

use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};

use super::settings::{Config, Service};
use super::Message;

pub const TELEGRAM: &str = "https://api.telegram.org";

pub async fn send(
    client: &Client,
    telegram: &str,
    config: &Config,
    message: &Message,
) -> Result<(), String> {
    let request = match &config.service {
        Service::Ntfy { server, topic } => ntfy(client, server, topic, config, message),
        Service::Telegram { chat } => {
            let text = [message.title.as_str(), &message.text, &config.link]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            client
                .post(format!("{telegram}/bot{}/sendMessage", config.key))
                .json(&json!({ "chat_id": chat, "text": text }))
        }
    };
    // The address holds the bot's token: it must get neither into the log nor to the UI.
    let failed = |e: reqwest::Error| {
        crate::msg!(
            "server_notify_unreachable",
            detail = root_cause(&e.without_url())
        )
    };
    let answer = request
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(failed)?;
    let status = answer.status();
    if status.is_success() {
        return Ok(());
    }
    // Telegram says what is wrong ("chat not found"). An ntfy address can be any server's, so
    // nothing of its answer is shown.
    let reason = match config.service {
        Service::Telegram { .. } => answer.json::<Value>().await.ok(),
        Service::Ntfy { .. } => None,
    };
    let reason = reason.and_then(|v| v["description"].as_str().map(str::to_string));
    Err(crate::msg!(
        "server_notify_refused",
        reason = reason.unwrap_or_else(|| format!("HTTP {}", status.as_u16()))
    ))
}

/// As JSON to the server's root: names in headers would have to be plain ASCII.
fn ntfy(
    client: &Client,
    server: &str,
    topic: &str,
    config: &Config,
    message: &Message,
) -> RequestBuilder {
    let mut body = json!({ "topic": topic, "title": message.title, "message": message.text });
    if !config.link.is_empty() {
        body["click"] = json!(config.link);
    }
    let request = client.post(server).json(&body);
    match config.key.is_empty() {
        true => request,
        false => request.bearer_auth(&config.key),
    }
}

/// "connection refused" rather than "error sending request".
fn root_cause(e: &reqwest::Error) -> String {
    let mut cause: &dyn std::error::Error = e;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}
