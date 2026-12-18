//! One Haul per data folder: the first start holds a lock on `haul.lock` and writes its port
//! and window token to `instance.json` (0600); a second start finds the lock taken and opens
//! the window of the running one instead.

use std::fs::{File, TryLockError};
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

/// How many ports after the wanted one are tried when it is taken.
pub const PORT_ATTEMPTS: u16 = 20;

const LOCK_FILE: &str = "haul.lock";
const INSTANCE_FILE: &str = "instance.json";

/// The lock of the running instance, held as long as the file stays open. `None`: another
/// Haul holds it.
pub fn lock(data: &Path) -> Result<Option<File>> {
    let path = data.join(LOCK_FILE);
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => {
            Err(e).with_context(|| format!("locking {}", path.display()))
        }
    }
}

/// Listens on 127.0.0.1, on `port` or, when that is taken, on the next free one.
pub async fn bind(port: u16) -> Result<TcpListener> {
    let mut last = None;
    for p in (0..PORT_ATTEMPTS).filter_map(|i| port.checked_add(i)) {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, p)).await {
            Ok(l) => return Ok(l),
            Err(e) => {
                tracing::info!("port {p} is taken ({e}), trying the next");
                last = Some(e);
            }
        }
        if port == 0 {
            break;
        }
    }
    match last {
        Some(e) => Err(e).with_context(|| {
            format!(
                "no free port on 127.0.0.1 from {port} to {}",
                port.saturating_add(PORT_ATTEMPTS - 1)
            )
        }),
        None => bail!("no port to try from {port}"),
    }
}

/// What a second start needs to open the window of the running instance.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Running {
    pub port: u16,
    /// Logs the window in (`POST /api/auth/desktop`); only this user can read the file.
    pub token: String,
}

impl Running {
    /// The address of the window. The token goes in the fragment, which the browser never
    /// sends: the UI posts it and removes it from the address.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/#desktop={}", self.port, self.token)
    }

    pub fn write(&self, data: &Path) -> Result<()> {
        super::paths::write_private(&data.join(INSTANCE_FILE), &serde_json::to_string(self)?)
    }

    pub fn read(data: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(data.join(INSTANCE_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The running instance, which may still be starting (holding the lock, not yet written).
    pub async fn wait_for(data: &Path) -> Result<Self> {
        for _ in 0..100 {
            if let Some(r) = Self::read(data) {
                return Ok(r);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!(
            "Haul is running already (lock on {}), but has not written {INSTANCE_FILE}",
            data.join(LOCK_FILE).display()
        )
    }

    pub fn remove(data: &Path) {
        let _ = std::fs::remove_file(data.join(INSTANCE_FILE));
    }
}
