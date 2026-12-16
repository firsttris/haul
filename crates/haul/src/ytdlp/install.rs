//! Installs Haul's own copy of yt-dlp: from the image, or from yt-dlp's releases.

use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

/// The standalone release file for this system: one program, no Python needed.
pub(super) fn asset() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("yt-dlp_linux"),
        ("linux", "aarch64") => Some("yt-dlp_linux_aarch64"),
        ("macos", _) => Some("yt-dlp_macos"),
        _ => None,
    }
}

/// Copies the image's yt-dlp to `dest`, where Haul can update it.
pub(super) async fn copy(from: &Path, dest: &Path) -> Result<(), String> {
    let bytes = tokio::fs::read(from)
        .await
        .map_err(|e| crate::msg!("server_ytdlp_installFailed", detail = e))?;
    write(dest, &bytes).await
}

/// Downloads the release file for this system from `base` (the folder of a release, holding
/// the program and `SHA2-256SUMS`) and installs it at `dest` once its checksum fits.
pub(super) async fn download(
    client: &reqwest::Client,
    base: &str,
    dest: &Path,
) -> Result<(), String> {
    let asset = asset().ok_or_else(|| crate::msg!("server_ytdlp_unsupported"))?;
    let fail = |e: String| crate::msg!("server_ytdlp_downloadFailed", detail = e);
    let sums = fetch(client, &format!("{base}/SHA2-256SUMS"))
        .await
        .map_err(fail)?;
    let expected = checksum_of(&String::from_utf8_lossy(&sums), asset)
        .ok_or_else(|| fail(format!("{asset} missing in SHA2-256SUMS")))?;
    tracing::info!("downloading yt-dlp ({asset})");
    let bytes = fetch(client, &format!("{base}/{asset}"))
        .await
        .map_err(fail)?;
    if hex::encode(Sha256::digest(&bytes)) != expected {
        return Err(crate::msg!("server_ytdlp_checksum"));
    }
    write(dest, &bytes).await
}

/// How long the release server may stay silent: before its answer, and between two pieces of
/// the file. A slow download goes on as long as data comes.
const IDLE: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(60)
};

async fn fetch(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let stalled = || format!("no data for {} s ({url})", IDLE.as_secs());
    let mut resp = tokio::time::timeout(IDLE, client.get(url).send())
        .await
        .map_err(|_| stalled())?
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {status} ({url})"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = tokio::time::timeout(IDLE, resp.chunk())
        .await
        .map_err(|_| stalled())?
        .map_err(|e| e.to_string())?
    {
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The checksum of `asset` in a `sha256sum` listing (`<hex>  <name>` per line).
pub(super) fn checksum_of(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == asset).then(|| hash.to_ascii_lowercase())
    })
}

/// Writes an executable program, first beside `dest` and then renamed onto it, so a cut-off
/// install never leaves half a program behind.
async fn write(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| crate::msg!("server_ytdlp_installFailed", detail = e);
    if let Some(dir) = dest.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(fail)?;
    }
    let part = dest.with_extension("part");
    tokio::fs::write(&part, bytes).await.map_err(fail)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o755);
        tokio::fs::set_permissions(&part, mode)
            .await
            .map_err(fail)?;
    }
    tokio::fs::rename(&part, dest).await.map_err(fail)
}
