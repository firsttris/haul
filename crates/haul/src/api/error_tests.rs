//! What an internal error tells the client.

use anyhow::{anyhow, Context};

use super::ApiError;

/// Texts written for the user still reach them, here what to do when an account cannot be
/// decrypted (`POST /accounts/{id}/check`).
#[test]
fn messages_for_the_user_are_kept() {
    let msg = crate::msg!("server_crypto_cannotDecrypt");
    let plain: ApiError = anyhow!(msg.clone()).into();
    assert_eq!(plain.message, msg);
}

/// Everything around them stays in the log.
#[test]
fn internal_details_are_not_sent() {
    let internal = crate::msg!("server_api_internalError");
    let e: ApiError = anyhow!("open /config/haul.db: denied").into();
    assert_eq!(e.message, internal);
    let msg = crate::msg!("server_proxy_gone");
    let e: ApiError = Err::<(), _>(anyhow!(msg.clone()))
        .context("reading /config/haul.db")
        .unwrap_err()
        .into();
    assert_eq!(e.message, msg);
}
