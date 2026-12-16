use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// yt-dlp's latest release on GitHub.
pub const YTDLP_RELEASE: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";

/// Runtime configuration, read once from environment variables.
#[derive(Clone, Debug)]
pub struct Config {
    pub listen: SocketAddr,
    /// Click'n'Load listener. `None` disables it.
    pub cnl_listen: Option<SocketAddr>,
    pub config_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub done_dir: PathBuf,
    /// Directory with plugins shipped in the image; `config_dir/plugins` overrides them by id.
    /// Unset: the plugins built into the binary.
    pub builtin_plugins: Option<PathBuf>,
    pub app_secret: String,
    pub initial_user: Option<(String, String)>,
    /// User-Agent sent to hosters; default: a current desktop browser.
    pub user_agent: Option<String>,
    /// Cloudflare solver (FlareSolverr/Byparr), used when the setting is empty.
    pub cf_solver: Option<String>,
    /// yt-dlp: a fixed program (`HAUL_YTDLP`), used as it is and never updated.
    pub ytdlp: Option<PathBuf>,
    /// The yt-dlp shipped in the image (`HAUL_YTDLP_BUNDLED`), copied to `<config>/bin` on the
    /// first start.
    pub ytdlp_bundled: Option<PathBuf>,
    /// Where yt-dlp's release files are downloaded from when there is none
    /// (`HAUL_YTDLP_RELEASE`, `off`: never download).
    pub ytdlp_release: Option<String>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let config_dir = PathBuf::from(var("HAUL_CONFIG_DIR").unwrap_or_else(|| "/config".into()));
        let listen = var("HAUL_LISTEN")
            .unwrap_or_else(|| "0.0.0.0:8080".into())
            .parse()
            .context("HAUL_LISTEN")?;
        let cnl_listen = match var("HAUL_CNL_LISTEN").as_deref() {
            Some("off") => None,
            Some(v) => Some(v.parse().context("HAUL_CNL_LISTEN")?),
            None => Some("127.0.0.1:9666".parse().unwrap()),
        };
        let app_secret = var("APP_SECRET").context(
            "APP_SECRET is not set; it encrypts stored account passwords and must stay stable",
        )?;
        let initial_user = match (var("HAUL_USER"), var("HAUL_PASSWORD")) {
            (Some(u), Some(p)) => Some((u, p)),
            _ => None,
        };
        Ok(Self {
            listen,
            cnl_listen,
            tmp_dir: PathBuf::from(var("HAUL_TMP_DIR").unwrap_or_else(|| "/downloads/tmp".into())),
            done_dir: PathBuf::from(
                var("HAUL_DONE_DIR").unwrap_or_else(|| "/downloads/done".into()),
            ),
            builtin_plugins: var("HAUL_BUILTIN_PLUGINS").map(PathBuf::from),
            config_dir,
            app_secret,
            initial_user,
            user_agent: var("HAUL_USER_AGENT"),
            cf_solver: var("HAUL_CF_SOLVER"),
            ytdlp: var("HAUL_YTDLP").map(PathBuf::from),
            ytdlp_bundled: var("HAUL_YTDLP_BUNDLED").map(PathBuf::from),
            ytdlp_release: match var("HAUL_YTDLP_RELEASE") {
                Some(v) if v == "off" => None,
                Some(v) => Some(v),
                None => Some(YTDLP_RELEASE.into()),
            },
        })
    }
}

impl Config {
    pub fn user_plugins(&self) -> PathBuf {
        self.config_dir.join("plugins")
    }

    pub fn db_path(&self) -> PathBuf {
        self.config_dir.join("haul.db")
    }
}
