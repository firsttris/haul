//! The extractors: which are installed, how they are called, and a run of one with its progress.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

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

/// Without a UTF-8 locale, as in the Docker image, unrar cuts names at the first character beyond
/// ASCII: files go missing or `Cannot create directory … File exists` (#207).
pub(super) fn new_command(tool: &Tool) -> Command {
    let mut cmd = Command::new(&tool.path);
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(set);
    let locale = locale.unwrap_or_default().to_lowercase();
    if !locale.contains("utf-8") && !locale.contains("utf8") {
        cmd.env("LC_ALL", "C.UTF-8");
    }
    cmd
}

/// `keep_permissions`: give the files the permissions stored in the archive.
pub(super) fn command(
    tool: &Tool,
    archive: &Path,
    dest: &Path,
    pw: &str,
    keep_permissions: bool,
) -> Command {
    unrar_command(tool, archive, dest, pw, keep_permissions, "x")
}

/// unrar without archive paths (`e`): every file directly into `dest`. Some archives have paths
/// unrar cannot create (`Cannot create directory … File exists`), or it silently truncates them at
/// a character its locale cannot show; the files themselves come out flat.
pub(super) fn flat_command(
    tool: &Tool,
    archive: &Path,
    dest: &Path,
    pw: &str,
    keep_permissions: bool,
) -> Command {
    unrar_command(tool, archive, dest, pw, keep_permissions, "e")
}

fn unrar_command(
    tool: &Tool,
    archive: &Path,
    dest: &Path,
    pw: &str,
    keep_permissions: bool,
    mode: &str,
) -> Command {
    let mut cmd = new_command(tool);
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
            cmd.arg(mode).arg("-o+");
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

/// Whether `pw` opens `file` in the archive, without writing anything.
pub(super) fn password_command(tool: &Tool, archive: &Path, pw: &str, file: &str) -> Command {
    let mut cmd = new_command(tool);
    // -spd: no wildcards in the name.
    cmd.args(["t", "-spd"])
        .arg(format!("-p{pw}"))
        .arg(format!("-i!{file}"))
        .arg(archive);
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

/// An extractor without any progress for this long hangs. Generous: a slow NAS is no hang.
pub(super) const STALLED: Duration = Duration::from_secs(30 * 60);
/// How long a killed extractor gets to go; one that waits for a dead network drive stays.
const KILL_TIME: Duration = Duration::from_secs(5);

/// Why an extractor did not come to its own end.
#[derive(Debug)]
pub(super) enum Stopped {
    Cancelled,
    /// See [`STALLED`].
    Stalled,
    /// It did not start, or its output could not be read.
    Error(std::io::Error),
}

impl From<std::io::Error> for Stopped {
    fn from(e: std::io::Error) -> Self {
        Self::Error(e)
    }
}

/// Ends the extractor with everything it started.
async fn kill(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        // SAFETY: signals the process group `run_tool` started; no memory involved.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    }
    let _ = tokio::time::timeout(KILL_TIME, child.kill()).await;
}

/// Returns once the process neither printed (`printed`: how much it did), read nor wrote anything
/// for `limit`. Never where the system does not tell what a process reads and writes.
async fn stalled(pid: Option<u32>, printed: &AtomicUsize, limit: Duration) {
    let activity = || {
        let io = std::fs::read_to_string(format!("/proc/{}/io", pid?)).ok()?;
        Some((io, printed.load(Ordering::Relaxed)))
    };
    let mut last = activity();
    let mut since = Instant::now();
    loop {
        tokio::time::sleep(limit / 30).await;
        let now = activity();
        if now.is_none() || now != last {
            last = now;
            since = Instant::now();
        } else if since.elapsed() >= limit {
            return;
        }
    }
}

/// Runs an extractor, reporting its percentage while it runs. `cancel` ends it, and so do
/// `limit` without any progress (see [`STALLED`]).
pub(super) async fn run_tool(
    mut cmd: Command,
    cancel: &CancellationToken,
    limit: Duration,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Run, Stopped> {
    use tokio::io::AsyncReadExt;
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stderr = child.stderr.take().expect("piped stderr");
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut out = Vec::new();
    let printed = AtomicUsize::new(0);
    let pid = child.id();
    let run = async {
        let mut chunk = [0u8; 8192];
        loop {
            let n = stdout.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            printed.fetch_add(n, Ordering::Relaxed);
            if let Some(p) = last_percent(&String::from_utf8_lossy(&chunk[..n])) {
                on_progress(p);
            }
            out.extend_from_slice(&chunk[..n]);
            if out.len() > 256 * 1024 {
                out.drain(..out.len() - 64 * 1024);
            }
        }
        Ok(child.wait().await?)
    };
    let ended = tokio::select! {
        ended = run => ended,
        () = cancel.cancelled() => Err(Stopped::Cancelled),
        () = stalled(pid, &printed, limit) => Err(Stopped::Stalled),
    };
    let status = match ended {
        Ok(status) => status,
        Err(stopped) => {
            kill(&mut child).await;
            return Err(stopped);
        }
    };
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

    async fn run(script: &str, limit: Duration) -> Result<Run, Stopped> {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        run_tool(cmd, &CancellationToken::new(), limit, &mut |_| {}).await
    }

    /// One that stands still is stopped; a slow one that prints, reads or writes is not.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_extractor_without_progress_is_stopped() {
        let limit = Duration::from_millis(600);
        let started = Instant::now();
        let hung = run("sleep 60 & wait", limit).await;
        assert!(matches!(hung, Err(Stopped::Stalled)));
        assert!(started.elapsed() < Duration::from_secs(20));
        let prints = "for i in 1 2 3 4 5 6; do echo $i; sleep 0.2; done";
        assert!(run(prints, limit).await.is_ok_and(|r| r.ok));
        let writes = "for i in 1 2 3 4 5 6; do echo $i > /dev/null; sleep 0.2; done";
        assert!(run(writes, limit).await.is_ok_and(|r| r.ok));
    }
}
