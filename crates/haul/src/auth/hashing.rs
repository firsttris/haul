//! Password hashing off the tokio worker threads, a few at a time.

use std::sync::Arc;

use crate::api::ApiResult;
use crate::crypto::{hash_password, verify_password};

/// Argon2 uses ~19 MiB per run: run at most two at once, and off the tokio worker threads.
pub(super) static HASH_GATE: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(2)));

pub(super) async fn hash_permit() -> tokio::sync::OwnedSemaphorePermit {
    HASH_GATE
        .clone()
        .acquire_owned()
        .await
        .expect("the hash gate stays open")
}

pub(super) async fn verify_off_thread(password: String, hash: String) -> bool {
    let permit = hash_permit().await;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        verify_password(&password, &hash)
    })
    .await
    .unwrap_or(false)
}

pub(super) async fn hash_off_thread(password: String) -> ApiResult<String> {
    let permit = hash_permit().await;
    Ok(tokio::task::spawn_blocking(move || {
        let _permit = permit;
        hash_password(&password)
    })
    .await??)
}
