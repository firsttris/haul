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
    /// Captcha solving service (`HAUL_CAPTCHA_SOLVER`, `_URL`, `_KEY`), used while none is
    /// chosen in the settings.
    pub captcha_solver: crate::solver::settings::Env,
    /// yt-dlp: a fixed program (`HAUL_YTDLP`), used as it is and never updated.
    pub ytdlp: Option<PathBuf>,
    /// The yt-dlp shipped in the image (`HAUL_YTDLP_BUNDLED`), copied to `<config>/bin` on the
    /// first start.
    pub ytdlp_bundled: Option<PathBuf>,
    /// Where yt-dlp's release files are downloaded from when there is none
    /// (`HAUL_YTDLP_RELEASE`, `off`: never download).
    pub ytdlp_release: Option<String>,
    /// Desktop mode (`haul desktop`, the AppImage): the token the window logs in with. Set, there
    /// is no login to create; the server listens on 127.0.0.1 only.
    pub desktop_token: Option<String>,
    /// Marks the session cookie `Secure` also when Haul itself only sees HTTP (TLS at a reverse
    /// proxy that does not set `X-Forwarded-Proto`). `HAUL_COOKIE_SECURE`.
    pub cookie_secure: bool,
}

/// Defaults that the environment variables override: the server's (Docker, systemd) or the
/// desktop's (`haul desktop`).
pub struct Defaults {
    pub config_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub done_dir: PathBuf,
    pub listen: SocketAddr,
    /// Used when `APP_SECRET` is not set; the server requires it.
    pub app_secret: Option<String>,
}

impl Defaults {
    pub fn server() -> Self {
        Self {
            config_dir: "/config".into(),
            tmp_dir: "/downloads/tmp".into(),
            done_dir: "/downloads/done".into(),
            listen: ([0, 0, 0, 0], 8080).into(),
            app_secret: None,
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_env_with(Defaults::server())
    }

    pub fn from_env_with(d: Defaults) -> Result<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let dir = |k: &str, default: PathBuf| var(k).map_or(default, PathBuf::from);
        let config_dir = dir("HAUL_CONFIG_DIR", d.config_dir);
        let listen = match var("HAUL_LISTEN") {
            Some(v) => v.parse().context("HAUL_LISTEN")?,
            None => d.listen,
        };
        let cnl_listen = match var("HAUL_CNL_LISTEN").as_deref() {
            Some("off") => None,
            Some(v) => Some(v.parse().context("HAUL_CNL_LISTEN")?),
            None => Some("127.0.0.1:9666".parse().unwrap()),
        };
        let app_secret = var("APP_SECRET").or(d.app_secret).context(
            "APP_SECRET is not set; it encrypts stored account passwords and must stay stable",
        )?;
        validate_app_secret(&app_secret)?;
        let initial_user = match (var("HAUL_USER"), var("HAUL_PASSWORD")) {
            (Some(u), Some(p)) => Some((u, p)),
            _ => None,
        };
        Ok(Self {
            listen,
            cnl_listen,
            tmp_dir: dir("HAUL_TMP_DIR", d.tmp_dir),
            done_dir: dir("HAUL_DONE_DIR", d.done_dir),
            builtin_plugins: var("HAUL_BUILTIN_PLUGINS").map(PathBuf::from),
            config_dir,
            app_secret,
            initial_user,
            user_agent: var("HAUL_USER_AGENT"),
            cf_solver: var("HAUL_CF_SOLVER"),
            captcha_solver: crate::solver::settings::Env {
                provider: var("HAUL_CAPTCHA_SOLVER"),
                url: var("HAUL_CAPTCHA_SOLVER_URL"),
                key: var("HAUL_CAPTCHA_SOLVER_KEY"),
            },
            ytdlp: var("HAUL_YTDLP").map(PathBuf::from),
            ytdlp_bundled: var("HAUL_YTDLP_BUNDLED").map(PathBuf::from),
            ytdlp_release: match var("HAUL_YTDLP_RELEASE") {
                Some(v) if v == "off" => None,
                Some(v) => Some(v),
                None => Some(YTDLP_RELEASE.into()),
            },
            desktop_token: None,
            cookie_secure: parse_flag(var("HAUL_COOKIE_SECURE").as_deref()),
        })
    }
}

/// `change-me` is the placeholder in the shipped Compose/Quadlet examples: keeping it would
/// encrypt every stored password with a public key.
fn validate_app_secret(secret: &str) -> Result<()> {
    if matches!(
        secret.trim().to_ascii_lowercase().as_str(),
        "change-me" | "changeme"
    ) {
        anyhow::bail!(
            "APP_SECRET is still the placeholder \"{}\"; set a random value (openssl rand -hex 32)",
            secret.trim()
        );
    }
    Ok(())
}

fn parse_flag(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

impl Config {
    pub fn user_plugins(&self) -> PathBuf {
        self.config_dir.join("plugins")
    }

    /// The post-processing scripts (`scripts/mod.rs`).
    pub fn scripts_dir(&self) -> PathBuf {
        self.config_dir.join("scripts")
    }

    pub fn db_path(&self) -> PathBuf {
        self.config_dir.join("haul.db")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_secrets_are_refused() {
        assert!(validate_app_secret("change-me").is_err());
        assert!(validate_app_secret(" CHANGEME ").is_err());
        assert!(validate_app_secret("0123456789abcdef").is_ok());
    }

    #[test]
    fn flags() {
        assert!(parse_flag(Some("true")));
        assert!(parse_flag(Some(" 1 ")));
        assert!(!parse_flag(Some("false")));
        assert!(!parse_flag(None));
    }
}
