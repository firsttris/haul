//! The extractors: which are installed, how they are called, and a run of one with its progress.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    SevenZip,
    Unrar,
    Unar,
}

#[derive(Debug, Clone)]
pub struct Tool {
    pub(super) kind: Kind,
    pub(super) path: PathBuf,
}

impl Tool {
    pub fn describe(&self) -> String {
        self.path.display().to_string()
    }

    pub(super) fn name(&self) -> &'static str {
        match self.kind {
            Kind::SevenZip => "7-Zip",
            Kind::Unrar => "unrar",
            Kind::Unar => "unar",
        }
    }
}

/// Resolves a program name: next to Haul's own program first (the AppImage brings `7zz` and
/// `unrar` in its `usr/bin`), then through `PATH`. An explicit path is taken as-is.
pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return p.is_file().then_some(p);
    }
    let own_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    own_dir
        .into_iter()
        .chain(std::env::split_paths(&path))
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// Installed extractors, best first. `HAUL_7Z` / `HAUL_UNRAR` override the lookup.
pub fn available_tools() -> Vec<Tool> {
    let mut tools = Vec::new();
    let pick = |var: &str, names: &[&str]| match std::env::var(var).ok().filter(|v| !v.is_empty()) {
        Some(v) => find_program(&v),
        None => names.iter().find_map(|n| find_program(n)),
    };
    if let Some(path) = pick("HAUL_UNRAR", &["unrar"]) {
        tools.push(Tool {
            kind: Kind::Unrar,
            path,
        });
    }
    // 7zz is current 7-Zip; 7z/7za are p7zip.
    if let Some(path) = pick("HAUL_7Z", &["7zz", "7z", "7za"]) {
        tools.push(Tool {
            kind: Kind::SevenZip,
            path,
        });
    }
    if let Some(path) = find_program("unar") {
        tools.push(Tool {
            kind: Kind::Unar,
            path,
        });
    }
    tools
}

pub(super) fn is_rar(archive: &Path) -> bool {
    archive
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rar"))
}

/// `keep_permissions`: give the files the permissions stored in the archive.
pub(super) fn command(
    tool: &Tool,
    archive: &Path,
    dest: &Path,
    pw: &str,
    keep_permissions: bool,
) -> Command {
    let mut cmd = Command::new(&tool.path);
    match tool.kind {
        Kind::SevenZip => {
            // -bsp1: progress in percent on stdout.
            cmd.arg("x")
                .arg("-y")
                .arg("-bsp1")
                .arg(format!("-o{}", dest.display()))
                .arg(format!("-p{pw}"))
                .arg(archive);
        }
        Kind::Unrar => {
            let pw = if pw.is_empty() {
                "-p-".to_string()
            } else {
                format!("-p{pw}")
            };
            cmd.arg("x").arg("-o+");
            if !keep_permissions {
                cmd.arg("-ai");
            }
            cmd.arg(pw).arg(archive).arg(format!("{}/", dest.display()));
        }
        Kind::Unar => {
            cmd.arg("-q").arg("-f").arg("-D").arg("-o").arg(dest);
            if !pw.is_empty() {
                cmd.arg("-p").arg(pw);
            }
            cmd.arg(archive);
        }
    }
    cmd
}

/// Last `NN%` in a chunk of tool output (7-Zip `-bsp1` and unrar redraw it with `\b`/`\r`).
fn last_percent(text: &str) -> Option<u8> {
    static PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,3})%").unwrap());
    PERCENT
        .captures_iter(text)
        .filter_map(|c| c[1].parse::<u8>().ok())
        .filter(|p| *p <= 100)
        .last()
}

/// How an extractor run ended, with its output (progress redraws removed).
pub(super) struct Run {
    pub(super) ok: bool,
    pub(super) code: Option<i32>,
    /// Killed by a signal, e.g. 11 when it crashed (exit status 139 in a shell).
    pub(super) signal: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace(['\u{8}', '\r'], "\n")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && last_percent(l).is_none_or(|_| l.len() > 12))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs an extractor, reporting its percentage while it runs.
pub(super) async fn run_tool(
    mut cmd: Command,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Run> {
    use tokio::io::AsyncReadExt;
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let mut stderr = child.stderr.take().expect("piped stderr");
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = stdout.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        if let Some(p) = last_percent(&String::from_utf8_lossy(&chunk[..n])) {
            on_progress(p);
        }
        out.extend_from_slice(&chunk[..n]);
        if out.len() > 256 * 1024 {
            out.drain(..out.len() - 64 * 1024);
        }
    }
    let status = child.wait().await?;
    let err = err_task.await.unwrap_or_default();
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let signal = None;
    Ok(Run {
        ok: status.success(),
        code: status.code(),
        signal,
        stdout: clean(&out),
        stderr: clean(&err),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_parsing() {
        assert_eq!(
            last_percent("  3% 1 - a.mkv\u{8}\u{8}\u{8}\u{8} 17% 1 - a.mkv"),
            Some(17)
        );
        assert_eq!(
            last_percent("Extracting  a.mkv   45%\u{8}\u{8}\u{8}\u{8}  46%"),
            Some(46)
        );
        assert_eq!(last_percent("Everything is Ok"), None);
    }
}
