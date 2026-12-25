//! Unpacks finished packages with `7z` (and `unrar` as fallback for RAR).

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use anyhow::{anyhow, Result};
use regex::Regex;
use tokio::process::Command;

use super::Engine;
use crate::db::{self, status};
use crate::events::Topic;
use crate::files;
use crate::scripts::Event;

/// [`files::file_names`] off the async runtime.
async fn file_names(dir: &Path) -> Vec<String> {
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || files::file_names(&dir))
        .await
        .unwrap_or_default()
}

/// First volume of each archive set among `names`, plus every file belonging to a set.
/// Which archive set a file belongs to, and whether it is the set's first volume
/// (`x.part3.rar` → set `x` of `.partN.rar`, not first).
fn set_key(name: &str) -> Option<(String, bool)> {
    let lower = name.to_lowercase();
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*)\.part0*(\d+)\.rar$").unwrap());
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*\.(?:7z|zip|rar))\.0*(\d+)$").unwrap());
    static RAR_OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*)\.r\d{2}$").unwrap());
    if let Some(c) = PART.captures(&lower) {
        return Some((format!("{}|part", &c[1]), &c[2] == "1"));
    }
    if let Some(c) = SPLIT.captures(&lower) {
        return Some((format!("{}|split", &c[1]), &c[2] == "1"));
    }
    if let Some(c) = RAR_OLD.captures(&lower) {
        return Some((format!("{}|rar", &c[1]), false));
    }
    if let Some(stem) = lower.strip_suffix(".rar") {
        return Some((format!("{stem}|rar"), true));
    }
    (lower.ends_with(".zip") || lower.ends_with(".7z")).then(|| (lower.clone(), true))
}

/// First volume and all volumes of one archive set.
pub type ArchiveSet = (String, Vec<String>);

/// The archive set of `name` among `names`: its first volume and all volumes.
/// Clicking any part (`part3.rar`, `.r01`, `.7z.002`) extracts the whole set.
pub fn archive_set(names: &[String], name: &str) -> Option<(String, Vec<String>)> {
    let (key, _) = set_key(name)?;
    let members: Vec<String> = names
        .iter()
        .filter(|n| set_key(n).is_some_and(|(k, _)| k == key))
        .cloned()
        .collect();
    let first = members
        .iter()
        .find(|n| set_key(n).is_some_and(|(_, f)| f))?
        .clone();
    Some((first, members))
}

/// How the volumes of a set are numbered: `x.part01.rar`, `x.7z.001`, or `x.rar`, `x.r00`, ….
#[derive(Clone, Copy, PartialEq, Debug)]
enum Numbering {
    Part,
    Split,
    OldRar,
}

/// A volume's place in its set: `base`, numbering, index (`x.rar` is 0 and `x.r00` 1 in the
/// old RAR naming) and the width of its number.
fn volume(name: &str) -> Option<(String, Numbering, u32, usize)> {
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(.*)\.part(\d+)\.rar$").unwrap());
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(.*\.(?:7z|zip|rar))\.(\d+)$").unwrap());
    static RAR_OLD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(.*)\.r(\d{2})$").unwrap());
    static RAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.*)\.rar$").unwrap());
    let num = |s: &str| s.parse::<u32>().ok();
    if let Some(c) = PART.captures(name) {
        return Some((c[1].to_string(), Numbering::Part, num(&c[2])?, c[2].len()));
    }
    if let Some(c) = SPLIT.captures(name) {
        return Some((c[1].to_string(), Numbering::Split, num(&c[2])?, c[2].len()));
    }
    if let Some(c) = RAR_OLD.captures(name) {
        return Some((c[1].to_string(), Numbering::OldRar, num(&c[2])? + 1, 2));
    }
    RAR.captures(name)
        .map(|c| (c[1].to_string(), Numbering::OldRar, 0, 2))
}

fn volume_name(base: &str, numbering: Numbering, index: u32, width: usize) -> String {
    match numbering {
        Numbering::Part => format!("{base}.part{index:0width$}.rar"),
        Numbering::Split => format!("{base}.{index:0width$}"),
        Numbering::OldRar if index == 0 => format!("{base}.rar"),
        Numbering::OldRar => format!("{base}.r{:02}", index - 1),
    }
}

/// A RAR variable-length integer (RAR5 "vint") at `b[at..]`: its value and length.
fn vint(b: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (i, byte) in b.get(at..)?.iter().take(10).enumerate() {
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

/// Whether the RAR file says another volume follows: its end-of-archive block, the last block of
/// every volume, has the flag "not last volume" (RAR5: end of archive flag 0x0001; RAR 2.9–4:
/// ENDARC_HEAD flag 0x0001, "archive continues in next volume"; rarlab technote). Some bytes
/// may follow the block (a RAR5 part01 of 2026-09-30 has 7 more, 7-Zip's "Tail Size = 7"), so
/// it is searched in the file's last bytes: the one nearest the end with a matching checksum.
/// `None` when it is no RAR or no such block is there, so nothing is assumed then.
fn rar_continues(path: &Path) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut sig = [0u8; 8];
    f.read_exact(&mut sig).ok()?;
    let rar5 = sig == *b"Rar!\x1a\x07\x01\x00";
    if !rar5 && sig[..7] != *b"Rar!\x1a\x07\x00" {
        return None;
    }
    let len = f.metadata().ok()?.len();
    let n = len.min(64);
    f.seek(SeekFrom::Start(len - n)).ok()?;
    let mut tail = vec![0u8; n as usize];
    f.read_exact(&mut tail).ok()?;
    let end = tail.len();
    if rar5 {
        // CRC32 (4 bytes), header size (vint), then type 5, header flags, end of archive flags;
        // the CRC covers the header from its size field to its end.
        for p in (0..end.saturating_sub(7)).rev() {
            let Some((size, size_len)) = vint(&tail, p + 4) else {
                continue;
            };
            let body = p + 4 + size_len;
            let Some(head_end) = usize::try_from(size).ok().and_then(|s| body.checked_add(s))
            else {
                continue;
            };
            if size < 3 || head_end > end {
                continue;
            }
            let crc = u32::from_le_bytes(tail[p..p + 4].try_into().ok()?);
            if crc32fast::hash(&tail[p + 4..head_end]) != crc {
                continue;
            }
            let Some((5, l1)) = vint(&tail, body) else {
                continue;
            };
            let (flags, l2) = vint(&tail, body + l1)?;
            let mut at = body + l1 + l2;
            if flags & 0x0001 != 0 {
                at += vint(&tail, at)?.1; // extra area size
            }
            if flags & 0x0002 != 0 {
                at += vint(&tail, at)?.1; // data size
            }
            if at >= head_end {
                return None;
            }
            return Some(vint(&tail, at)?.0 & 0x0001 != 0);
        }
        None
    } else {
        // HEAD_CRC (2), HEAD_TYPE 0x7b, HEAD_FLAGS (2), HEAD_SIZE (2, 7 to 13 with the optional
        // fields); the CRC is the low half of the CRC32 of the header from HEAD_TYPE on.
        for p in (0..end.saturating_sub(6)).rev() {
            if tail[p + 2] != 0x7b {
                continue;
            }
            let size = u16::from_le_bytes([tail[p + 5], tail[p + 6]]) as usize;
            if !(7..=13).contains(&size) || p + size > end {
                continue;
            }
            let crc = u16::from_le_bytes([tail[p], tail[p + 1]]);
            if crc32fast::hash(&tail[p + 2..p + size]) as u16 != crc {
                continue;
            }
            return Some(u16::from_le_bytes([tail[p + 3], tail[p + 4]]) & 0x0001 != 0);
        }
        None
    }
}

/// The volumes a set in `dir` lacks, like JD before it extracts (ExtractionExtension: an
/// incomplete archive is not extracted; ArchiveType.getMissingArchiveFiles: gaps in the
/// numbering). Beyond the numbering: the last RAR volume there says whether another follows,
/// so a lone `part01.rar` of a larger set counts as incomplete.
pub(super) fn missing_volumes(dir: &Path, members: &[String]) -> Vec<String> {
    let vols: Vec<(String, Numbering, u32, usize)> =
        members.iter().filter_map(|m| volume(m)).collect();
    let Some((base, numbering, _, _)) = vols.first().cloned() else {
        return Vec::new();
    };
    let width = vols.iter().map(|v| v.3).max().unwrap_or(1);
    let present: std::collections::BTreeSet<u32> = vols.iter().map(|v| v.2).collect();
    let start = if numbering == Numbering::OldRar { 0 } else { 1 };
    let max = present.iter().max().copied().unwrap_or(start);
    let mut missing: Vec<String> = (start..=max)
        .filter(|i| !present.contains(i))
        .map(|i| volume_name(&base, numbering, i, width))
        .collect();
    if numbering != Numbering::Split {
        let last = members
            .iter()
            .find(|m| volume(m).is_some_and(|v| v.2 == max));
        if let Some(last) = last {
            if rar_continues(&dir.join(last)) == Some(true) {
                missing.push(volume_name(&base, numbering, max + 1, width));
            }
        }
    }
    missing
}

/// Whether the last volume there says that no other follows, or the archive has only one file.
pub(super) fn rar_ends(dir: &Path, members: &[String]) -> bool {
    let last = members
        .iter()
        .filter_map(|m| volume(m).map(|v| (v.2, m)))
        .max();
    match last {
        Some((_, name)) => rar_continues(&dir.join(name)) == Some(false),
        // `x.zip`, `x.7z`
        None => true,
    }
}

pub fn find_archives(names: &[String]) -> (Vec<String>, Vec<String>) {
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\.part0*(\d+)\.rar$").unwrap());
    static RAR_OLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.r\d{2}$").unwrap());
    static SPLIT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\.(7z|zip|rar)\.0*(\d+)$").unwrap());
    let mut first = Vec::new();
    let mut all = Vec::new();
    for n in names {
        let lower = n.to_lowercase();
        if let Some(c) = PART.captures(n) {
            all.push(n.clone());
            if &c[1] == "1" {
                first.push(n.clone());
            }
        } else if let Some(c) = SPLIT.captures(n) {
            all.push(n.clone());
            if &c[2] == "1" {
                first.push(n.clone());
            }
        } else if RAR_OLD.is_match(n) {
            all.push(n.clone());
        } else if lower.ends_with(".rar") || lower.ends_with(".zip") || lower.ends_with(".7z") {
            all.push(n.clone());
            first.push(n.clone());
        }
    }
    (first, all)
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
struct Run {
    ok: bool,
    code: Option<i32>,
    /// Killed by a signal, e.g. 11 when it crashed (exit status 139 in a shell).
    signal: Option<i32>,
    stdout: String,
    stderr: String,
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
async fn run_tool(mut cmd: Command, on_progress: &mut (dyn FnMut(u8) + Send)) -> Result<Run> {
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

/// What went wrong in a failed run, as far as it can be told from the output.
#[derive(Default, Clone, Copy)]
struct Causes {
    crashed: bool,
    wrong_password: bool,
    unsupported: bool,
    no_space: bool,
    /// unrar does not say why it cannot write; mostly the disk is full.
    not_written: bool,
    damaged: bool,
}

impl Causes {
    fn add(&mut self, other: Causes) {
        self.crashed |= other.crashed;
        self.wrong_password |= other.wrong_password;
        self.unsupported |= other.unsupported;
        self.no_space |= other.no_space;
        self.not_written |= other.not_written;
        self.damaged |= other.damaged;
    }

    /// unar can call a wrong password damage.
    fn as_told_by(self, tool: &Tool) -> Self {
        Self {
            damaged: self.damaged && tool.kind != Kind::Unar,
            ..self
        }
    }

    fn disk(self) -> bool {
        self.no_space || self.not_written
    }

    /// Damaged for certain: with a wrong password every extractor names the password too, also
    /// for a RAR4, where it can only tell by the checksum ("Corrupt file or wrong password").
    fn only_damaged(self) -> bool {
        self.damaged && !self.wrong_password && !self.crashed
    }
}

/// The lines of a failed run that say what went wrong: everything on stderr, and the lines
/// of stdout that read like an error (7-Zip and unrar print a lot of archive info there).
fn error_lines(run: &Run) -> Vec<String> {
    static ERROR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)error|cannot|can't|wrong password|incorrect password|unsupported|crc failed|checksum|corrupt|damaged|no space|denied|unexpected end|failed|is not supported").unwrap()
    });
    let mut lines: Vec<String> = run.stderr.lines().map(str::to_string).collect();
    lines.extend(
        run.stdout
            .lines()
            .filter(|l| ERROR.is_match(l))
            .map(str::to_string),
    );
    let mut seen = std::collections::HashSet::new();
    lines.retain(|l| seen.insert(l.clone()));
    lines
}

fn causes(run: &Run) -> Causes {
    let text = format!("{}\n{}", run.stdout, run.stderr).to_lowercase();
    // unrar asks what to do now, gets no answer and ends with 255.
    let not_written = text.contains("write error in the file");
    Causes {
        // A shell reports a signal as 128 + n (139 = segfault).
        crashed: run.signal.is_some() || (run.code.is_some_and(|c| c > 128) && !not_written),
        // Any mention of a password, like pyLoad's UnRar extractor (`_RE_BADPWD = "password"`):
        // unrar says "The specified password is incorrect." or "wrong password", 7-Zip "Wrong
        // password", unar "requires a password".
        wrong_password: text.contains("password") || text.contains("encrypted file"),
        unsupported: text.contains("unsupported method") || text.contains("is not supported"),
        no_space: text.contains("no space left") || text.contains("disk full"),
        not_written,
        damaged: text.contains("crc failed")
            || text.contains("checksum error")
            || text.contains("data error")
            || text.contains("is corrupt")
            || text.contains("unexpected end"),
    }
}

/// 7-Zip extracted everything and only could not set the files' permissions, which a ZFS dataset
/// with NFSv4 ACLs refuses (TrueNAS, `aclmode=restricted`): it ends with an error then, though
/// the files are complete. Anything wrong with the contents or the archive is on stderr as well.
fn only_permissions_failed(tool: &Tool, run: &Run) -> bool {
    let mut lines = run.stderr.lines().peekable();
    tool.kind == Kind::SevenZip
        && run.code == Some(2)
        && lines.peek().is_some()
        && lines.all(|l| l.starts_with("ERROR: Cannot set file attribute : errno=1 :"))
}

/// Whether the file system refuses to set permissions in `dir` (see [`only_permissions_failed`]).
/// Tried on a file of its own: on `dir` itself it would drop the setgid bit if Haul is not in the
/// folder's group, and the extracted files would no longer get that group.
fn refuses_permissions(dir: &Path) -> bool {
    let probe = dir.join(".haul-permissions");
    let refused = std::fs::File::create_new(&probe)
        .and_then(|f| f.set_permissions(f.metadata()?.permissions()))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    let _ = std::fs::remove_file(&probe);
    refused
}

/// One line for a failed run: the tool, how it ended and its error lines.
fn describe_run(tool: &Tool, run: &Run) -> String {
    let how = match (run.signal, run.code) {
        (Some(sig), _) => crate::msg!("server_extract_crashedSignal", signal = sig),
        (None, Some(c)) if c > 128 => crate::msg!("server_extract_crashedCode", code = c),
        (None, Some(c)) => crate::msg!("server_extract_code", code = c),
        (None, None) => String::new(),
    };
    let mut lines = error_lines(run);
    if lines.is_empty() {
        // Nothing that reads like an error: the last lines, which at least show how far it got.
        lines = run
            .stdout
            .lines()
            .rev()
            .take(2)
            .map(str::to_string)
            .collect();
        lines.reverse();
    }
    lines.truncate(3);
    let detail = lines.join(" · ");
    let name = tool.name();
    if detail.is_empty() {
        format!("{name} ({how})")
    } else {
        format!("{name} ({how}): {detail}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    SevenZip,
    Unrar,
    Unar,
}

/// How `Engine::extract_package` ended when it did not fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extraction {
    /// The package has no archives.
    Nothing,
    /// Its archives were extracted.
    Done,
    /// Another extraction of the package is running; that one carries on.
    Busy,
}

/// Which of a package's archive sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sets {
    All,
    /// Without those already extracted while the package loaded (`early.rs`).
    Left,
}

#[derive(Debug, Clone)]
pub struct Tool {
    kind: Kind,
    path: PathBuf,
}

impl Tool {
    pub fn describe(&self) -> String {
        self.path.display().to_string()
    }

    fn name(&self) -> &'static str {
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

fn is_rar(archive: &Path) -> bool {
    archive
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rar"))
}

/// `keep_permissions`: give the files the permissions stored in the archive.
fn command(tool: &Tool, archive: &Path, dest: &Path, pw: &str, keep_permissions: bool) -> Command {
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

/// Why an archive could not be extracted: the message for the UI, and whether a password
/// is what is missing (then another one may still open it).
#[derive(Debug)]
struct Failed {
    message: String,
    wrong_password: bool,
    /// The next archive would fail the same way: no extractor, or the disk is full.
    ends_run: bool,
}

/// What the archives of one extraction learn from each other.
#[derive(Default)]
pub(super) struct Attempts {
    /// The password that opened the last archive.
    last_success: Option<String>,
    /// Nobody answered the question for a password: the next archive does not ask again.
    unanswered: bool,
}

/// Where one attempt extracts to: a hidden folder next to the archive, one per archive (two
/// packages may extract into the same folder at once).
fn staging_dir(archive: &Path, dest: &Path) -> PathBuf {
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    dest.join(format!(".haul-extract-{name}"))
}

/// Validates the staging tree and merges it into the destination folder.
fn validate_and_merge(from: &Path, to: &Path) -> std::io::Result<()> {
    validate_tree(from, from)?;
    merge_into(from, to)
}

/// Rejects entries an archive must never put into the done folder: symlinks, special files and
/// anything that is neither a regular file nor a directory. Runs on the staging tree before it
/// is merged, so a symlink planted by an archive does not end up in the user's folders.
fn validate_tree(root: &Path, dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
            let name = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            return Err(std::io::Error::other(crate::msg!(
                "server_extract_unsafeEntry",
                name = name
            )));
        }
        if kind.is_dir() {
            validate_tree(root, &path)?;
        }
    }
    Ok(())
}

/// Moves everything from `from` into `to`, replacing files of the same name and merging
/// folders, then removes `from`. A file where `to` has a folder (or the other way round) is an
/// error: a folder of the user's is never replaced.
fn merge_into(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let is_dir = entry.file_type()?.is_dir();
        match std::fs::symlink_metadata(&dst) {
            Ok(m) if m.is_dir() && is_dir => merge_into(&src, &dst)?,
            Ok(m) if m.is_dir() || is_dir => {
                return Err(std::io::Error::other(crate::msg!(
                    "server_extract_exists",
                    path = dst.display()
                )))
            }
            _ => std::fs::rename(&src, &dst)?,
        }
    }
    std::fs::remove_dir_all(from).or_else(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(e)
        }
    })
}

fn log_failure(archive: &Path, tool: &Tool, run: &Run) {
    let tail = format!("{}\n{}", run.stdout, run.stderr);
    let tail = &tail[tail.floor_char_boundary(tail.len().saturating_sub(4000))..];
    tracing::warn!(
        archive = %archive.display(),
        tool = %tool.describe(),
        code = ?run.code,
        signal = ?run.signal,
        "extractor failed, its output:\n{tail}"
    );
}

/// Tries `candidates` in order (`""`: no password) with each extractor; the password that
/// opened the archive.
///
/// Every attempt extracts into `staging_dir` first, and only a successful one is moved into
/// `dest`. 7-Zip with a wrong password leaves empty files behind (ZIP), and with `-y` it would
/// empty files an earlier extraction put there; a damaged archive leaves half files. None of
/// that reaches the folder now.
async fn extract_one(
    archive: &Path,
    dest: &Path,
    candidates: &[String],
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<String, Failed> {
    // unrar handles RAR best (RAR5, volumes); 7-Zip builds without the RAR codec cannot.
    let tools: Vec<Tool> = available_tools()
        .into_iter()
        .filter(|t| t.kind != Kind::Unrar || is_rar(archive))
        .collect();
    if tools.is_empty() {
        return Err(Failed {
            message: crate::msg!("server_extract_noTool"),
            wrong_password: false,
            ends_run: true,
        });
    }
    // Per tool, its first failure (without password) says the most; the others add causes.
    let mut failures: Vec<(Kind, String)> = Vec::new();
    let mut found = Causes::default();
    let staging = staging_dir(archive, dest);
    // Removing a large extraction takes a while: off the async runtime.
    let remove = |dir: &Path| {
        let dir = dir.to_path_buf();
        async move {
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
        }
    };
    'passwords: for pw in candidates {
        let mut round = Causes::default();
        for tool in &tools {
            remove(&staging).await;
            if let Err(e) = tokio::fs::create_dir_all(&staging).await {
                return Err(Failed {
                    message: format!("{}: {e}", staging.display()),
                    wrong_password: false,
                    ends_run: false,
                });
            }
            let cmd = command(tool, archive, &staging, pw, !refuses_permissions(&staging));
            let run = run_tool(cmd, on_progress).await;
            if matches!(&run, Ok(r) if r.ok || only_permissions_failed(tool, r)) {
                let (from, to) = (staging.clone(), dest.to_path_buf());
                let moved = tokio::task::spawn_blocking(move || validate_and_merge(&from, &to))
                    .await
                    .map_err(std::io::Error::other)
                    .and_then(|r| r);
                remove(&staging).await;
                return match moved {
                    Ok(()) => Ok(pw.clone()),
                    Err(e) => Err(Failed {
                        message: crate::msg!("server_extract_notMoved", error = e),
                        wrong_password: false,
                        ends_run: false,
                    }),
                };
            }
            remove(&staging).await;
            let line = match run {
                Ok(run) => {
                    let c = causes(&run);
                    found.add(c);
                    round.add(c.as_told_by(tool));
                    log_failure(archive, tool, &run);
                    describe_run(tool, &run)
                }
                Err(e) => format!("{}: {e}", tool.name()),
            };
            if !failures.iter().any(|(k, _)| *k == tool.kind) {
                failures.push((tool.kind, line));
            }
            if round.disk() {
                break 'passwords;
            }
        }
        if round.only_damaged() {
            break;
        }
    }
    let has_unrar = tools.iter().any(|t| t.kind == Kind::Unrar);
    let lines = failures.into_iter().map(|(_, l)| l).collect();
    Err(Failed {
        message: failure_message(is_rar(archive), has_unrar, found, lines),
        wrong_password: found.wrong_password && !found.disk(),
        ends_run: found.disk(),
    })
}

/// The archive's name without volume and type (`x.part01.rar`, `x.7z.001` → `x`), which JD
/// tries as a password too (ExtractionController: `passwordList.add(archive.getName())`).
fn archive_name(file: &str) -> String {
    static TYPE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:\.part0*\d+)?\.(?:rar|zip|7z)(?:\.\d+)?$").unwrap());
    TYPE.replace(file, "").to_string()
}

/// The passwords to try, in JD's order (ExtractionController): none, the package's, the
/// archive's name, the archive password list. Each also trimmed if that differs (JD: "try
/// trimmed password"); no duplicates.
fn candidates(package: &[String], archive_file: &str, list: &[String]) -> Vec<String> {
    let name = archive_name(archive_file);
    let mut out: Vec<String> = vec![String::new()];
    for pw in package.iter().chain([&name]).chain(list) {
        for p in [pw.as_str(), pw.trim()] {
            if !p.is_empty() && !out.iter().any(|o| o == p) {
                out.push(p.to_string());
            }
        }
    }
    out
}

pub(super) fn package_passwords(package: Option<&db::Package>) -> Vec<String> {
    package
        .and_then(|p| p.passwords.as_deref())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

// Only reuse a successful password from this extraction run. Keep every fallback.
fn prefer_success(known: &mut Vec<String>, previous: Option<&str>) {
    if let Some(pw) = previous.filter(|s| !s.is_empty()) {
        known.retain(|candidate| candidate != pw);
        known.insert(0, pw.to_owned());
    }
}

/// A list as the user typed it: without empty lines and duplicates, order kept.
fn clean_passwords(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in list {
        let p = p.trim_end_matches(['\r', '\n']).to_string();
        if !p.trim().is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// The error for the UI: what to do about it (most likely cause first), then what each
/// extractor said.
fn failure_message(rar: bool, has_unrar: bool, found: Causes, failures: Vec<String>) -> String {
    let hint = if found.no_space {
        Some(crate::msg!("server_extract_noSpace"))
    } else if found.wrong_password {
        Some(crate::msg!("server_extract_wrongPassword"))
    } else if rar && !has_unrar && (found.crashed || found.unsupported) {
        Some(crate::msg!("server_extract_rarNeedsUnrar"))
    } else if found.crashed {
        Some(crate::msg!("server_extract_crashed"))
    } else if found.damaged {
        Some(crate::msg!("server_extract_damaged"))
    } else {
        None
    };
    let detail = failures.join("; ");
    match hint {
        Some(h) => crate::msg!("server_extract_failedHint", hint = h, detail = detail),
        None => crate::msg!("server_extract_failed", detail = detail),
    }
}

/// Marks the package for its extraction once all its files are finished. `pending` survives a
/// restart (`resume_pending_extractions`) and goes again if there is nothing to extract.
/// `auto_extract`: the setting, for a package without its own.
pub(super) async fn expect_extraction(
    db: &mut sqlx::SqliteConnection,
    package_id: i64,
    auto_extract: bool,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE packages SET extract = 'pending', extract_error = NULL
         WHERE id = ?1 AND extract IS NOT 'running' AND COALESCE(auto_extract, ?3)
         AND NOT EXISTS (SELECT 1 FROM downloads WHERE package_id = ?1 AND status != ?2)",
    )
    .bind(package_id)
    .bind(status::FINISHED)
    .bind(auto_extract)
    .execute(db)
    .await?;
    Ok(())
}

/// Whether archives of the package were extracted already: by itself, or as volumes of an archive
/// it shares with another package in its folder.
fn extracted_early(pkg: &db::Package, downloads: &[db::Download]) -> bool {
    pkg.extracted || downloads.iter().any(|d| d.extracted)
}

impl Engine {
    /// The settings with what the package brings along instead (`AddLinks::auto_extract`, …).
    /// Takes the package itself, as read when its extraction began: it can be off the list
    /// before the end ("Clear finished"), and its choice still counts.
    fn extraction_settings(&self, package: Option<&db::Package>) -> db::Settings {
        let settings = self.settings();
        let Some(p) = package else { return settings };
        db::Settings {
            auto_extract: p.auto_extract.unwrap_or(settings.auto_extract),
            delete_archives: p.delete_archives.unwrap_or(settings.delete_archives),
            remove_archive_downloads: p
                .remove_archive_downloads
                .unwrap_or(settings.remove_archive_downloads),
            ask_archive_password: p
                .ask_archive_password
                .unwrap_or(settings.ask_archive_password),
            ..settings
        }
    }

    /// A download finished: once the whole package is done, extract it and/or move it.
    pub(super) async fn on_download_finished(self: Arc<Self>, package_id: i64) {
        let Ok(downloads) = db::package_downloads(&self.db, package_id).await else {
            return;
        };
        let Ok(package) = db::get_package(&self.db, package_id).await else {
            return;
        };
        let settings = self.extraction_settings(package.as_ref());
        let auto_extract = settings.auto_extract;
        if downloads.iter().any(|d| d.status != status::FINISHED) {
            if auto_extract && settings.extract_early {
                self.extract_early(package_id).await;
            }
            return;
        }
        // Without extraction there is nothing to wait for.
        if auto_extract && self.waits_for_volumes(package_id).await {
            tracing::info!(package_id, "extract: waiting for volumes still downloading");
            self.drop_pending_extraction(package_id).await;
            return;
        }
        self.complete_package(package_id, auto_extract).await;
    }

    /// Whether every archive of the package has a volume still loading in another package of
    /// its folder: that one's end starts the extraction.
    async fn waits_for_volumes(&self, package_id: i64) -> bool {
        let groups = self.package_sets(package_id, Sets::Left).await;
        for (dir, sets) in &groups {
            let loading = self.loading_names(dir).await;
            if !sets
                .iter()
                .all(|(_, members)| self.loading_volumes(members, &loading).is_some())
            {
                return false;
            }
        }
        !groups.is_empty()
    }

    /// The expected extraction does not come (see `expect_extraction`).
    async fn drop_pending_extraction(&self, package_id: i64) {
        let dropped =
            sqlx::query("UPDATE packages SET extract = NULL WHERE id = ? AND extract = 'pending'")
                .bind(package_id)
                .execute(&self.db)
                .await;
        match dropped {
            Ok(r) if r.rows_affected() > 0 => self.events.changed(Topic::Downloads),
            Ok(_) => {}
            Err(e) => tracing::warn!(package_id, "extract: {e:#}"),
        }
    }

    /// All files of the package are done: extract it if that is on, then tell the scripts it is
    /// finished. A failed extraction is `extract.failed` instead, and one that another run
    /// has in hand ends there.
    async fn complete_package(&self, package_id: i64, extract: bool) {
        // Before the extraction: it may take the downloads, and the package, off the list.
        let finished = self.finished_package(package_id).await;
        if extract {
            match self.extract_sets(package_id, Sets::Left).await {
                Ok(Extraction::Busy) => return,
                Ok(Extraction::Done) => {}
                Ok(Extraction::Nothing) => self.drop_pending_extraction(package_id).await,
                Err(e) => {
                    tracing::warn!(package_id, "extract: {e:#}");
                    return;
                }
            }
        } else {
            // Switched off since the last file ended.
            self.drop_pending_extraction(package_id).await;
        }
        if let Some(finished) = finished {
            self.package_finished_script_event(finished).await;
        }
    }

    pub(super) async fn resume_pending_extractions(self: Arc<Self>) {
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM packages WHERE extract = 'pending'")
            .fetch_all(&self.db)
            .await
            .unwrap_or_default();
        for id in ids {
            if self.waits_for_volumes(id).await {
                self.drop_pending_extraction(id).await;
                continue;
            }
            self.complete_package(id, true).await;
        }
    }

    /// The package's archive sets, per folder it downloaded into (its folder and the
    /// subfolders of a crawled folder, each extracted where it is): those with at least one
    /// file the package downloaded, with all their volumes. Another package's archives in the
    /// same folder stay out (a Linksammler package started in parts shares its folder), so they
    /// are neither extracted twice nor, half downloaded, the reason this package fails. If none
    /// of the package's files is there any more (renamed or moved in Fertig): every set in the
    /// folder. Folders without sets are left out.
    pub(super) async fn package_sets(
        &self,
        package_id: i64,
        which: Sets,
    ) -> Vec<(PathBuf, Vec<ArchiveSet>)> {
        let Ok(Some(pkg)) = db::get_package(&self.db, package_id).await else {
            return Vec::new();
        };
        let downloads = db::package_downloads(&self.db, package_id)
            .await
            .unwrap_or_default();
        // Only the folders it downloads into: a package wholly in subfolders leaves the
        // archives of another package in its main folder alone.
        let mut dirs = Vec::new();
        for d in &downloads {
            let dir = self.download_dir(&pkg, d);
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        if dirs.is_empty() {
            dirs.push(self.package_dir(&pkg));
        }
        let mut groups = Vec::new();
        for dir in dirs {
            let names = file_names(&dir).await;
            let finished: Vec<&db::Download> = downloads
                .iter()
                .filter(|d| d.status == status::FINISHED && self.download_dir(&pkg, d) == dir)
                .collect();
            // Archives extracted before and deleted since were not renamed, also if another
            // package in the folder extracted them.
            let present = (which == Sets::Left && extracted_early(&pkg, &downloads))
                || finished.iter().any(|d| names.contains(&d.name));
            let own: Vec<&str> = finished
                .iter()
                .filter(|d| which == Sets::All || !d.extracted)
                .map(|d| d.name.as_str())
                .collect();
            let sets: Vec<ArchiveSet> = find_archives(&names)
                .0
                .iter()
                .filter_map(|first| archive_set(&names, first))
                .filter(|(_, members)| {
                    !present || members.iter().any(|m| own.contains(&m.as_str()))
                })
                .collect();
            if !sets.is_empty() {
                groups.push((dir, sets));
            }
        }
        groups
    }

    /// Extracts the package's archives in its folder (see `package_sets`) and records the
    /// result on the package.
    pub async fn extract_package(&self, package_id: i64) -> Result<Extraction> {
        self.extract_sets(package_id, Sets::All).await
    }

    /// Whether nothing is left for the extraction at the end of the package because its archives
    /// were extracted early; the package is done then.
    async fn all_extracted_early(&self, pkg: &db::Package) -> Result<bool> {
        let downloads = db::package_downloads(&self.db, pkg.id).await?;
        if !extracted_early(pkg, &downloads) {
            return Ok(false);
        }
        sqlx::query(
            "UPDATE packages SET extracted = 1,
             extract = CASE extract WHEN 'pending' THEN 'done' ELSE extract END WHERE id = ?",
        )
        .bind(pkg.id)
        .execute(&self.db)
        .await?;
        self.events.changed(Topic::Downloads);
        Ok(true)
    }

    async fn extract_sets(&self, package_id: i64, which: Sets) -> Result<Extraction> {
        // An archive being extracted early ends first; none starts once this counts as running.
        let mut early_failed = self.early.lock().await;
        // Until it counts as running: from then on the folder cannot change.
        let folder = self.folder_lock(package_id);
        let folder = folder.read().await;
        let pkg = match db::get_package(&self.db, package_id).await? {
            Some(pkg) => pkg,
            // Emptied while this waited, by the early extraction of an archive it shares.
            None if which == Sets::Left => return Ok(Extraction::Nothing),
            None => return Err(anyhow!(crate::msg!("server_package_notFound"))),
        };
        let groups = self.package_sets(package_id, which).await;
        let failed_early = early_failed.remove(&package_id).is_some();
        let started =
            which == Sets::Left && self.settings().extract_early && (pkg.extracted || failed_early);
        if groups.is_empty() && which == Sets::Left && self.all_extracted_early(&pkg).await? {
            return Ok(Extraction::Done);
        }
        if groups.is_empty() {
            return Ok(Extraction::Nothing);
        }
        let claimed = sqlx::query(
            "UPDATE packages SET extract = 'running', extract_error = NULL
             WHERE id = ? AND (extract IS NULL OR extract != 'running')",
        )
        .bind(package_id)
        .execute(&self.db)
        .await?;
        if claimed.rows_affected() == 0 {
            return Ok(Extraction::Busy);
        }
        drop(folder);
        drop(early_failed);
        self.events.changed(Topic::Downloads);
        if !started {
            self.package_script_event(Event::ExtractStarted, &pkg, None);
        }
        let passwords = package_passwords(Some(&pkg));
        let mut errors = Vec::new();
        let mut attempts = Attempts::default();
        for (dir, sets) in groups {
            let rel = files::relative(&self.done_dir(), &dir);
            if let Err(e) = self
                .extract_dir(
                    &dir,
                    &rel,
                    Some(&pkg),
                    &passwords,
                    Some(sets),
                    &mut attempts,
                )
                .await
            {
                errors.push(format!("{e:#}"));
            }
        }
        let error = (!errors.is_empty()).then(|| errors.join("\n"));
        sqlx::query("UPDATE packages SET extract = ?, extract_error = ? WHERE id = ?")
            .bind(if error.is_some() { "failed" } else { "done" })
            .bind(&error)
            .bind(package_id)
            .execute(&self.db)
            .await?;
        self.events.changed(Topic::Downloads);
        self.events.changed(Topic::Files);
        let outcome = match error {
            Some(e) => {
                self.package_script_event(Event::ExtractFailed, &pkg, Some(&e));
                Err(anyhow!(e))
            }
            None => Ok(Extraction::Done),
        };
        self.queue_finished_script_event().await;
        outcome
    }

    /// Extracts every archive set directly inside `dir` (or only the sets `only`: first volume
    /// and all volumes), reporting the overall percentage under `rel` (the folder relative to
    /// the done folder).
    pub(super) async fn extract_dir(
        &self,
        dir: &Path,
        rel: &str,
        package: Option<&db::Package>,
        passwords: &[String],
        only: Option<Vec<ArchiveSet>>,
        attempts: &mut Attempts,
    ) -> Result<()> {
        let package_id = package.map(|p| p.id);
        let sets: Vec<ArchiveSet> = match only {
            Some(sets) => sets,
            None => {
                let names = file_names(dir).await;
                find_archives(&names)
                    .0
                    .iter()
                    .filter_map(|first| archive_set(&names, first))
                    .collect()
            }
        };
        let (ready, mut errors) = self.complete_only(dir, sets).await;
        let n = ready.len().max(1) as u32;
        self.set_extract_progress(rel, package_id, Some(0));
        // One that fails does not keep the others packed; what went wrong is told at the end.
        for (i, (first, volumes)) in ready.iter().enumerate() {
            let mut report = |p: u8| {
                self.set_extract_progress(
                    rel,
                    package_id,
                    Some(((i as u32 * 100 + p as u32) / n) as u8),
                );
            };
            let run = self.extract_archive(dir, first, package, passwords, attempts, &mut report);
            match run.await {
                Ok(()) => self.archive_extracted(dir, volumes, package).await,
                Err(e) => {
                    errors.push(format!("{first}: {}", e.message));
                    if e.ends_run {
                        break;
                    }
                }
            }
        }
        self.set_extract_progress(rel, package_id, None);
        match errors.is_empty() {
            true => Ok(()),
            false => Err(anyhow!(errors.join("\n"))),
        }
    }

    /// The sets with all their volumes, and what is wrong with the others (JD leaves an
    /// incomplete archive alone and says so).
    async fn complete_only(
        &self,
        dir: &Path,
        sets: Vec<ArchiveSet>,
    ) -> (Vec<ArchiveSet>, Vec<String>) {
        let loading = self.loading_names(dir).await;
        let mut incomplete = Vec::new();
        let mut ready = Vec::new();
        for (first, volumes) in sets {
            if let Some(names) = self.loading_volumes(&volumes, &loading) {
                incomplete.push(crate::msg!(
                    "server_extract_notDownloaded",
                    archive = first,
                    names = names.join(", ")
                ));
                continue;
            }
            let missing = missing_volumes(dir, &volumes);
            if missing.is_empty() {
                ready.push((first, volumes));
                continue;
            }
            tracing::info!(archive = %first, missing = ?missing, "extract: archive incomplete");
            incomplete.push(crate::msg!(
                "server_extract_partsMissing",
                archive = first,
                missing = missing.join(", ")
            ));
        }
        (ready, incomplete)
    }

    /// Marks the package and, if that is on, removes the archive's files and downloads: at once,
    /// so a package of many archives needs less room, and one that fails keeps only its own.
    async fn archive_extracted(
        &self,
        dir: &Path,
        volumes: &[String],
        package: Option<&db::Package>,
    ) {
        let marked = sqlx::query("UPDATE packages SET extracted = 1 WHERE id = ?")
            .bind(package.map(|p| p.id))
            .execute(&self.db)
            .await;
        if let Err(e) = marked {
            tracing::warn!("extract: {e}");
        }
        let settings = self.extraction_settings(package);
        if settings.delete_archives {
            for name in volumes {
                let _ = tokio::fs::remove_file(dir.join(name)).await;
            }
        }
        // JD `isDeleteArchiveDownloadlinksAfterExtraction`: the extracted volumes' entries go
        // from the list (an emptied package with them); the package's other files stay.
        if settings.remove_archive_downloads {
            self.remove_finished(dir, volumes).await;
        }
    }

    /// Takes the finished downloads called `names` in `dir` off the list.
    async fn remove_finished(&self, dir: &Path, names: &[String]) {
        let ids: Vec<i64> = self
            .downloads_in_dir(dir)
            .await
            .into_iter()
            .filter(|d| d.status == status::FINISHED && names.contains(&d.name))
            .map(|d| d.id)
            .collect();
        if let Err(e) = self.delete(&ids).await {
            tracing::warn!("extract: removing the archive downloads: {e:#}");
        }
    }

    /// The downloads that go into `dir`, of any package there (into its folder or a subfolder).
    pub(super) async fn downloads_in_dir(&self, dir: &Path) -> Vec<db::Download> {
        let Ok(dir) = dir.canonicalize() else {
            return Vec::new();
        };
        let packages: Vec<db::Package> = sqlx::query_as("SELECT * FROM packages")
            .fetch_all(&self.db)
            .await
            .unwrap_or_default();
        let mut downloads = Vec::new();
        for p in packages {
            let Ok(base) = self.package_dir(&p).canonicalize() else {
                continue;
            };
            if !dir.starts_with(&base) {
                continue;
            }
            downloads.extend(
                db::package_downloads(&self.db, p.id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|d| {
                        self.download_dir(&p, d)
                            .canonicalize()
                            .is_ok_and(|d| d == dir)
                    }),
            );
        }
        downloads
    }

    /// Names of the downloads not finished yet that go into `dir` (any package there).
    async fn loading_names(&self, dir: &Path) -> Vec<String> {
        self.downloads_in_dir(dir)
            .await
            .into_iter()
            .filter(|d| d.status != status::FINISHED)
            .map(|d| d.name)
            .collect()
    }

    /// The downloads among `loading` that belong to the set of `members` (JD: an archive with
    /// a part not downloaded yet is incomplete), if any.
    pub(super) fn loading_volumes(
        &self,
        members: &[String],
        loading: &[String],
    ) -> Option<Vec<String>> {
        let key = members.iter().find_map(|m| set_key(m))?.0;
        let names: Vec<String> = loading
            .iter()
            .filter(|n| set_key(n).is_some_and(|(k, _)| k == key))
            .cloned()
            .collect();
        (!names.is_empty()).then_some(names)
    }

    /// One archive set in `dir`: the known passwords first, then, if none opens it and asking
    /// is on, the user (JD: ExtractionController `PASSWORD_NEEDED_TO_CONTINUE`, answered by
    /// ExtractPasswordDialog in ExtractionListenerList). JD asks once; Haul asks again after a
    /// wrong answer, up to three times like for download passwords. The password that opened
    /// it goes to the front of the archive password list (JD ExtractionExtension.addPassword).
    async fn extract_archive(
        &self,
        dir: &Path,
        file: &str,
        package: Option<&db::Package>,
        package_passwords: &[String],
        attempts: &mut Attempts,
        on_progress: &mut (dyn FnMut(u8) + Send),
    ) -> Result<(), Failed> {
        let archive = dir.join(file);
        let mut known = candidates(package_passwords, file, &self.archive_passwords().await);
        prefer_success(&mut known, attempts.last_success.as_deref());
        let mut failed = match extract_one(&archive, dir, &known, on_progress).await {
            Ok(pw) => {
                self.remember_archive_password(&pw).await;
                if !pw.is_empty() {
                    attempts.last_success = Some(pw);
                }
                return Ok(());
            }
            Err(f) => f,
        };
        let ask = self.extraction_settings(package).ask_archive_password && !attempts.unanswered;
        let Some(asker) = self.plugins.captchas() else {
            return Err(failed);
        };
        if !failed.wrong_password || !ask {
            return Err(failed);
        }
        let name = package.map(|p| p.name.as_str());
        for attempt in 0..3 {
            let pw = match asker.ask_archive_password(file, name, attempt > 0).await {
                Ok(pw) => pw,
                // Cancelled or no answer in time: the failure as it was.
                Err(_) => {
                    attempts.unanswered = true;
                    break;
                }
            };
            match extract_one(&archive, dir, std::slice::from_ref(&pw), on_progress).await {
                Ok(pw) => {
                    self.remember_archive_password(&pw).await;
                    if !pw.is_empty() {
                        attempts.last_success = Some(pw);
                    }
                    return Ok(());
                }
                Err(f) => {
                    let again = f.wrong_password;
                    failed = f;
                    if !again {
                        break;
                    }
                }
            }
        }
        Err(failed)
    }

    /// The archive password list (Settings → Archive passwords).
    pub async fn archive_passwords(&self) -> Vec<String> {
        db::get_setting(&self.db, db::ARCHIVE_PASSWORDS)
            .await
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Replaces the archive password list; empty lines and duplicates are dropped.
    pub async fn set_archive_passwords(&self, list: Vec<String>) -> Result<Vec<String>> {
        let _lock = self.archive_passwords.lock().await;
        let list = clean_passwords(list);
        db::set_setting(
            &self.db,
            db::ARCHIVE_PASSWORDS,
            &serde_json::to_string(&list)?,
        )
        .await?;
        self.events.changed(Topic::Settings);
        Ok(list)
    }

    /// A password that opened an archive: first in the list from now on (JD addPassword:
    /// "avoid duplicates", `add(0, pw)`).
    async fn remember_archive_password(&self, pw: &str) {
        if pw.is_empty() {
            return;
        }
        let _lock = self.archive_passwords.lock().await;
        let mut list = self.archive_passwords().await;
        if list.first().is_some_and(|p| p == pw) {
            return;
        }
        list.retain(|p| p != pw);
        list.insert(0, pw.to_string());
        match serde_json::to_string(&list) {
            Ok(json) => {
                if let Err(e) = db::set_setting(&self.db, db::ARCHIVE_PASSWORDS, &json).await {
                    tracing::warn!("saving the archive password: {e:#}");
                }
                self.events.changed(Topic::Settings);
            }
            Err(e) => tracing::warn!("saving the archive password: {e:#}"),
        }
    }

    /// "Entpacken" in the Fertig view for the selected entries. A folder: all archive sets in it
    /// (through its package if it has one, which keeps passwords and status). A file: the set
    /// it belongs to, whichever volume was picked; several volumes of one set run once. Runs in
    /// the background, one job after the other.
    pub fn extract_paths(self: &Arc<Self>, paths: &[String]) -> Result<()> {
        let mut jobs: Vec<(PathBuf, Option<ArchiveSet>)> = Vec::new();
        for rel in paths {
            let path = files::resolve(&self.done_dir(), rel)?;
            let job = if path.is_dir() {
                (path, None)
            } else {
                let dir = path
                    .parent()
                    .ok_or_else(|| anyhow!(crate::msg!("server_files_invalidPath")))?
                    .to_path_buf();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let set = archive_set(&files::file_names(&dir), &name).ok_or_else(|| {
                    anyhow!(crate::msg!("server_extract_notArchive", name = name))
                })?;
                (dir, Some(set))
            };
            // A whole folder covers its sets; a set is only needed once.
            let covered = jobs.iter().any(|(d, s)| {
                *d == job.0
                    && (s.is_none() || s.as_ref().map(|x| &x.0) == job.1.as_ref().map(|x| &x.0))
            });
            if !covered {
                if job.1.is_none() {
                    jobs.retain(|(d, _)| *d != job.0);
                }
                jobs.push(job);
            }
        }
        if jobs.is_empty() {
            anyhow::bail!(crate::msg!("server_extract_nothingSelected"));
        }
        for (dir, _) in &jobs {
            if self
                .extract_progress_of(&files::relative(&self.done_dir(), dir))
                .is_some()
            {
                anyhow::bail!(crate::msg!(
                    "server_extract_alreadyRunning",
                    path = dir.display()
                ));
            }
        }
        let this = self.clone();
        tokio::spawn(async move {
            for (dir, set) in jobs {
                let folder = files::relative(&this.done_dir(), &dir);
                let package = this.package_for_dir(&dir).await;
                let result = match (package, set) {
                    (Some(id), None) => this.extract_package(id).await.map(|_| ()),
                    (package, set) => {
                        let package = match package {
                            Some(id) => db::get_package(&this.db, id).await.ok().flatten(),
                            None => None,
                        };
                        let passwords = package_passwords(package.as_ref());
                        let only = set.map(|s| vec![s]);
                        this.extract_dir(
                            &dir,
                            &folder,
                            package.as_ref(),
                            &passwords,
                            only,
                            &mut Attempts::default(),
                        )
                        .await
                    }
                };
                let mut errors = this.folder_errors.lock().unwrap();
                match result {
                    Ok(()) => errors.remove(&folder),
                    Err(e) => errors.insert(folder.clone(), format!("{e:#}")),
                };
                drop(errors);
                this.events.changed(Topic::Files);
            }
        });
        Ok(())
    }

    /// The package whose folder `dir` is, if any.
    pub async fn package_for_dir(&self, dir: &Path) -> Option<i64> {
        let packages: Vec<db::Package> = sqlx::query_as("SELECT * FROM packages")
            .fetch_all(&self.db)
            .await
            .ok()?;
        let dir = dir.canonicalize().ok()?;
        packages
            .into_iter()
            .find(|p| self.package_dir(p).canonicalize().is_ok_and(|d| d == dir))
            .map(|p| p.id)
    }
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

    /// A RAR5 volume as far as the check reads it: signature, some data, end of archive block
    /// (rarlab technote: CRC32, size 3, type 5, flags 0, end of archive flags).
    fn rar5(continues: bool) -> Vec<u8> {
        let mut b = b"Rar!\x1a\x07\x01\x00".to_vec();
        b.extend([0u8; 40]);
        let body = [0x03, 0x05, 0x00, u8::from(continues)];
        b.extend(crc32fast::hash(&body).to_le_bytes());
        b.extend(body);
        b
    }

    /// A RAR 2.9–4 volume: signature, data, ENDARC_HEAD (type 0x7b), with the volume number
    /// field (flag 0x0008) when `vol` is given.
    fn rar4(continues: bool, vol: Option<u16>) -> Vec<u8> {
        let mut b = b"Rar!\x1a\x07\x00".to_vec();
        b.extend([0u8; 40]);
        let flags: u16 = u16::from(continues) | if vol.is_some() { 0x0008 } else { 0 };
        let size: u16 = 7 + if vol.is_some() { 2 } else { 0 };
        let mut head = vec![0x7b];
        head.extend(flags.to_le_bytes());
        head.extend(size.to_le_bytes());
        if let Some(v) = vol {
            head.extend(v.to_le_bytes());
        }
        b.extend((crc32fast::hash(&head) as u16).to_le_bytes());
        b.extend(head);
        b
    }

    #[test]
    fn rar_end_block_says_whether_a_volume_follows() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        assert_eq!(rar_continues(&at("a", rar5(true))), Some(true));
        assert_eq!(rar_continues(&at("b", rar5(false))), Some(false));
        assert_eq!(rar_continues(&at("c", rar4(true, None))), Some(true));
        assert_eq!(rar_continues(&at("d", rar4(false, Some(3)))), Some(false));
        assert_eq!(rar_continues(&at("e", rar4(true, Some(0)))), Some(true));
        // The end of a real part01 (2026-09-30): the block, then 7 more bytes.
        let mut real = b"Rar!\x1a\x07\x01\x00".to_vec();
        real.extend([
            0x3b, 0x85, 0xa8, 0xa0, 0x98, 0x7c, 0x0a, 0x03, 0x02, 0x80, 0xea, 0xf9, 0xc7, 0xf8,
            0x4b, 0xdd, 0x01, 0x8b, 0x47, 0x51, 0x26, 0x03, 0x05, 0x04, 0x01, 0x00, 0x00, 0x00,
            0x00, 0xd9, 0xac, 0xb5,
        ]);
        assert_eq!(rar_continues(&at("real", real.clone())), Some(true));
        // The same as the last volume: flag 0, with its checksum.
        let n = real.len();
        real[n - 8] = 0x00;
        let crc = crc32fast::hash(&real[n - 11..n - 7]).to_le_bytes();
        real[n - 15..n - 11].copy_from_slice(&crc);
        assert_eq!(rar_continues(&at("real-last", real)), Some(false));
        let mut r4 = rar4(true, None);
        r4.extend([0u8; 5]);
        assert_eq!(rar_continues(&at("r4-tail", r4)), Some(true));
        // A wrong checksum, no end block or no RAR at all: nothing is assumed.
        let mut bad = rar5(true);
        let n = bad.len();
        bad[n - 5] ^= 0xff;
        assert_eq!(rar_continues(&at("f", bad)), None);
        assert_eq!(
            rar_continues(&at("g", b"Rar!\x1a\x07\x01\x00 data".to_vec())),
            None
        );
        assert_eq!(rar_continues(&at("h", b"PK\x03\x04 zip".to_vec())), None);
        assert_eq!(rar_continues(&at("i", Vec::new())), None);
    }

    #[test]
    fn rar_ends_with_its_last_volume() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["x.part1.rar", "x.part2.rar"].map(String::from);
        std::fs::write(dir.path().join(&names[0]), rar5(true)).unwrap();
        std::fs::write(dir.path().join(&names[1]), rar5(false)).unwrap();
        assert!(!rar_ends(dir.path(), &names[..1]));
        assert!(rar_ends(dir.path(), &names));
        assert!(rar_ends(dir.path(), &["x.zip".into()]));
        assert!(!rar_ends(dir.path(), &["x.7z.001".into()]));
    }

    #[test]
    fn missing_volumes_from_numbering_and_the_last_volume() {
        let dir = tempfile::tempdir().unwrap();
        let put =
            |name: &str, bytes: Vec<u8>| std::fs::write(dir.path().join(name), bytes).unwrap();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // A lone first part of a larger set (the case of 2026-09-30).
        put("G.part01.rar", rar5(true));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["G.part01.rar"])),
            ["G.part02.rar"]
        );
        // A gap, and the last one there says it is the last.
        put("G.part03.rar", rar5(false));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["G.part01.rar", "G.part03.rar"])),
            ["G.part02.rar"]
        );
        put("G.part02.rar", rar5(true));
        assert!(missing_volumes(
            dir.path(),
            &names(&["G.part01.rar", "G.part02.rar", "G.part03.rar"])
        )
        .is_empty());
        // The last one there wants another: the next one is missing, in the set's width.
        put("H.part1.rar", rar5(true));
        put("H.part2.rar", rar5(true));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["H.part1.rar", "H.part2.rar"])),
            ["H.part3.rar"]
        );
        // Old RAR naming: x.rar, x.r00, x.r01.
        put("Old.rar", rar4(true, None));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["Old.rar"])),
            ["Old.r00"]
        );
        put("Old.r01", rar4(false, Some(2)));
        assert_eq!(
            missing_volumes(dir.path(), &names(&["Old.rar", "Old.r01"])),
            ["Old.r00"]
        );
        put("Old.r00", rar4(true, Some(1)));
        assert!(missing_volumes(dir.path(), &names(&["Old.rar", "Old.r00", "Old.r01"])).is_empty());
        // A single RAR that is no volume, split files (only gaps count) and 7z/zip: complete.
        put("One.rar", rar5(false));
        assert!(missing_volumes(dir.path(), &names(&["One.rar"])).is_empty());
        assert_eq!(
            missing_volumes(dir.path(), &names(&["B.7z.001", "B.7z.003"])),
            ["B.7z.002"]
        );
        assert!(missing_volumes(dir.path(), &names(&["B.7z.001"])).is_empty());
        assert!(missing_volumes(dir.path(), &names(&["Film.7z"])).is_empty());
        // Unreadable end (not written yet, other format): only the numbering decides.
        assert!(missing_volumes(dir.path(), &names(&["Gone.part01.rar"])).is_empty());
    }

    #[test]
    fn set_of_any_volume() {
        let names: Vec<String> = [
            "X.part1.rar",
            "X.part2.rar",
            "X.part3.rar",
            "Y.part1.rar",
            "old.rar",
            "old.r00",
            "a.7z.001",
            "a.7z.002",
            "m.mkv",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (first, members) = archive_set(&names, "X.part3.rar").unwrap();
        assert_eq!(first, "X.part1.rar");
        assert_eq!(members, ["X.part1.rar", "X.part2.rar", "X.part3.rar"]);
        assert_eq!(archive_set(&names, "old.r00").unwrap().0, "old.rar");
        assert_eq!(archive_set(&names, "a.7z.002").unwrap().1.len(), 2);
        assert!(archive_set(&names, "m.mkv").is_none());
        // First part missing: nothing to start with.
        assert!(archive_set(&names[1..3], "X.part2.rar").is_none());
    }

    /// JD's order: none, the package's, the archive's name, the list; trimmed variants, no
    /// duplicates.
    #[test]
    fn password_candidates() {
        assert_eq!(archive_name("Film.part01.rar"), "Film");
        assert_eq!(archive_name("a.7z.001"), "a");
        assert_eq!(archive_name("x.ZIP"), "x");
        let got = candidates(
            &["pkg ".into(), "".into()],
            "Film.part1.rar",
            &["list".into(), "pkg".into(), "Film".into()],
        );
        assert_eq!(got, ["", "pkg ", "pkg", "Film", "list"]);
        assert_eq!(
            clean_passwords(vec![
                " a".into(),
                "".into(),
                "  ".into(),
                " a".into(),
                "b\r".into()
            ]),
            [" a", "b"]
        );
    }

    #[test]
    fn prefer_success_is_local_and_preserves_fallbacks() {
        let mut known = candidates(&["pkg".into()], "a.rar", &["saved".into()]);
        prefer_success(&mut known, None);
        assert_eq!(known, ["", "pkg", "a", "saved"]);
        prefer_success(&mut known, Some("saved"));
        assert_eq!(known, ["saved", "", "pkg", "a"]);
        prefer_success(&mut known, Some("pkg"));
        assert_eq!(known, ["pkg", "saved", "", "a"]);
        prefer_success(&mut known, Some("new"));
        assert_eq!(known, ["new", "pkg", "saved", "", "a"]);
    }

    #[test]
    fn archive_sets() {
        let names: Vec<String> = [
            "a.part1.rar",
            "a.part2.rar",
            "b.part01.rar",
            "b.part02.rar",
            "c.zip",
            "d.7z.001",
            "d.7z.002",
            "e.rar",
            "e.r00",
            "movie.mkv",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (first, all) = find_archives(&names);
        assert_eq!(
            first,
            vec!["a.part1.rar", "b.part01.rar", "c.zip", "d.7z.001", "e.rar"]
        );
        assert_eq!(all.len(), 9);
    }
}

/// Held by tests that change `PATH` or need the real extractors on it.
#[cfg(test)]
pub(crate) static PATH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tool_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Finds extractors on PATH, calls them with 7-Zip's arguments and explains a missing one.
    /// (One test, because it changes the process-wide PATH.)
    #[tokio::test]
    async fn discovery_and_missing_tools() {
        let _path = PATH_LOCK.lock().await;
        let saved_path = std::env::var_os("PATH");
        std::env::remove_var("HAUL_7Z");
        std::env::remove_var("HAUL_UNRAR");
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let out = dir.path().join("out");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let archive = dir.path().join("a.zip");
        std::process::Command::new("python3")
            .args(["-c", "import zipfile,sys; z=zipfile.ZipFile(sys.argv[1],'w'); z.writestr('hello.txt','hi'); z.close()"])
            .arg(&archive)
            .status()
            .unwrap();

        std::env::set_var("PATH", &bin);
        assert!(available_tools().is_empty());
        let none = [String::new()];
        let err = extract_one(&archive, &out, &none, &mut |_| {})
            .await
            .unwrap_err()
            .message;
        let err = crate::i18n::german(&err);
        assert!(err.contains("kein Entpacker gefunden"), "{err}");
        assert!(err.contains("apt install 7zip unrar"), "{err}");

        // Stand-in for 7-Zip: `7zz x -y -bsp1 -o<dir> -p<pw> <archive>`, printing progress like 7-Zip.
        let fake = bin.join("7zz");
        std::fs::write(
            &fake,
            "#!/usr/bin/env python3\nimport sys, zipfile\na = sys.argv[1:]\nassert a[:3] == ['x', '-y', '-bsp1']\n\
             for p in (0, 40, 80):\n    sys.stdout.write('%3d%% 1 - hello.txt' % p + '\\b' * 20); sys.stdout.flush()\n\
             zipfile.ZipFile(a[-1]).extractall(next(x[2:] for x in a if x.startswith('-o')))\n\
             print('Everything is Ok')\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        let tools = available_tools();
        assert_eq!(tools.len(), 1);
        assert!(tools[0].describe().ends_with("/7zz"));
        let mut seen = Vec::new();
        assert_eq!(
            extract_one(&archive, &out, &none, &mut |p| seen.push(p))
                .await
                .unwrap(),
            ""
        );
        assert_eq!(seen.last(), Some(&80), "{seen:?}");
        assert_eq!(
            std::fs::read_to_string(out.join("hello.txt")).unwrap(),
            "hi"
        );

        // 7-Zip crashing on a RAR archive (seen with 7-Zip 23.01's RAR module): the archive
        // info, then a segfault. The message names the crash and recommends unrar.
        std::fs::write(
            &fake,
            "#!/usr/bin/env python3\nimport os, signal, sys\n\
             print('Extracting archive: a.rar'); print('Type = Rar'); print('Blocks = 125'); print('Volumes = 1')\n\
             sys.stdout.flush(); os.kill(os.getpid(), signal.SIGSEGV)\n",
        )
        .unwrap();
        let rar = dir.path().join("a.rar");
        std::fs::write(&rar, b"Rar!").unwrap();
        let err = extract_one(&rar, &out, &none, &mut |_| {})
            .await
            .unwrap_err();
        assert!(!err.wrong_password);
        let de = crate::i18n::german(&err.message);
        assert!(de.contains("Signal 11"), "{de}");
        assert!(de.contains("unrar installieren"), "{de}");
        match saved_path {
            Some(p) => std::env::set_var("PATH", p),
            None => std::env::remove_var("PATH"),
        }
    }
}

#[cfg(test)]
mod message_tests {
    use super::*;

    fn run(code: Option<i32>, signal: Option<i32>, stdout: &str, stderr: &str) -> Run {
        Run {
            ok: false,
            code,
            signal,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    /// 7-Zip 23.01 where every chmod fails with EPERM.
    #[test]
    fn complete_files_without_their_permissions_are_a_success() {
        let attribute =
            "ERROR: Cannot set file attribute : errno=1 : Operation not permitted : out/a.txt";
        let ok = |code, stderr: &str| {
            only_permissions_failed(&SEVEN, &run(code, None, "Sub items Errors: 2", stderr))
        };
        assert!(ok(Some(2), attribute));
        assert!(ok(Some(2), &format!("{attribute}\n{attribute}")));
        for other in [
            "ERROR: CRC Failed : sub/b.bin",
            "ERROR: Data Error in encrypted file. Wrong password? : a.txt",
            "ERRORS:\nUnexpected end of archive",
        ] {
            assert!(!ok(Some(2), &format!("{attribute}\n{other}")), "{other}");
        }
        assert!(!ok(Some(2), ""));
        assert!(!ok(Some(8), attribute));
        assert!(!ok(None, attribute));
    }

    #[test]
    fn unrar_leaves_the_permissions_out_only_where_they_are_refused() {
        let unrar = Tool {
            kind: Kind::Unrar,
            path: "/usr/bin/unrar".into(),
        };
        let skips = |keep| {
            command(&unrar, Path::new("a.rar"), Path::new("out"), "", keep)
                .as_std()
                .get_args()
                .any(|a| a == "-ai")
        };
        assert!(skips(false));
        assert!(!skips(true));
        assert!(!refuses_permissions(tempfile::tempdir().unwrap().path()));
    }

    const SEVEN: Tool = Tool {
        kind: Kind::SevenZip,
        path: PathBuf::new(),
    };

    /// 7-Zip 23.01's RAR module crashing: only the archive info on stdout, no error line.
    #[test]
    fn crash_names_the_signal_and_recommends_unrar_for_rar() {
        let r = run(
            None,
            Some(11),
            "Extracting archive: a.rar\nType = Rar\nSolid = -\nBlocks = 125\nMultivolume = -\nVolumes = 1",
            "",
        );
        let c = causes(&r);
        assert!(c.crashed);
        let line = describe_run(&SEVEN, &r);
        assert_eq!(
            crate::i18n::german(&line),
            "7-Zip (abgestürzt (Signal 11)): Multivolume = - · Volumes = 1"
        );
        let msg = failure_message(true, false, c, vec![line.clone()]);
        let de = crate::i18n::german(&msg);
        assert!(de.contains("unrar installieren"), "{de}");
        assert!(de.contains("Signal 11"), "{de}");
        // With unrar present (it failed too) or for a zip, no unrar advice.
        assert!(
            !crate::i18n::german(&failure_message(true, true, c, vec![line.clone()]))
                .contains("unrar installieren")
        );
        assert!(
            !crate::i18n::german(&failure_message(false, false, c, vec![line]))
                .contains("unrar installieren")
        );
        // A shell reports the same crash as 139.
        assert!(causes(&run(Some(139), None, "", "")).crashed);
    }

    #[test]
    fn error_lines_come_from_stderr_and_error_like_stdout() {
        let r = run(
            Some(2),
            None,
            "Type = 7z\nSolid = +\nSub items Errors: 1\nArchives with Errors: 1",
            "ERROR: Data Error in encrypted file. Wrong password? : film.mkv",
        );
        let c = causes(&r);
        assert!(c.wrong_password && !c.crashed);
        let line = crate::i18n::german(&describe_run(&SEVEN, &r));
        assert!(
            line.starts_with(
                "7-Zip (Code 2): ERROR: Data Error in encrypted file. Wrong password? : film.mkv"
            ),
            "{line}"
        );
        let msg = crate::i18n::german(&failure_message(false, false, c, vec![]));
        assert!(msg.contains("Archiv-Passwörter"), "{msg}");
        // unrar's wordings.
        for out in [
            "The specified password is incorrect.",
            "CRC failed in the encrypted file x.mkv. Corrupt file or wrong password.",
        ] {
            assert!(
                causes(&run(Some(11), None, "", out)).wrong_password,
                "{out}"
            );
        }
        assert!(!causes(&run(Some(2), None, "", "Unexpected end of archive")).wrong_password);
    }
}

#[cfg(test)]
mod staging_tests {
    use super::*;

    /// 7-Zip with a wrong password leaves empty files (ZIP) and, with `-y`, empties the files an
    /// earlier extraction put there. Attempts go through a staging folder, so neither happens.
    #[tokio::test]
    async fn wrong_password_leaves_the_folder_as_it_was() {
        let _path = PATH_LOCK.lock().await;
        let Some(seven) = available_tools()
            .into_iter()
            .find(|t| t.kind == Kind::SevenZip)
        else {
            eprintln!("skipped: 7-Zip is not installed");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let dest = dir.path().join("Film");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(src.join("a.txt"), "new a").unwrap();
        std::fs::write(src.join("sub/b.txt"), "new b").unwrap();
        let archive = dest.join("Film.zip");
        let ok = std::process::Command::new(&seven.path)
            .current_dir(&src)
            .args(["a", "-tzip", "-psecret"])
            .arg(&archive)
            .args(["a.txt", "sub"])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok);
        // An earlier extraction, and a folder of the user's.
        std::fs::write(dest.join("a.txt"), "old a").unwrap();
        std::fs::create_dir_all(dest.join("sub")).unwrap();
        std::fs::write(dest.join("sub/mine.txt"), "mine").unwrap();

        let err = extract_one(&archive, &dest, &["".into(), "wrong".into()], &mut |_| {})
            .await
            .unwrap_err();
        assert!(err.wrong_password, "{}", err.message);
        assert_eq!(
            std::fs::read_to_string(dest.join("a.txt")).unwrap(),
            "old a"
        );
        assert!(!dest.join("sub/b.txt").exists());
        let mut names: Vec<String> = std::fs::read_dir(&dest)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["Film.zip", "a.txt", "sub"]);

        // The right password: files replaced, folders merged, the staging folder gone.
        let pw = extract_one(
            &archive,
            &dest,
            &["wrong".into(), "secret".into()],
            &mut |_| {},
        )
        .await
        .unwrap();
        assert_eq!(pw, "secret");
        assert_eq!(
            std::fs::read_to_string(dest.join("a.txt")).unwrap(),
            "new a"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("sub/b.txt")).unwrap(),
            "new b"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("sub/mine.txt")).unwrap(),
            "mine"
        );
        assert!(!staging_dir(&archive, &dest).exists());
    }

    /// A download folder that hands its group on to new files (setgid), of a group Haul is not
    /// in: setting permissions on such a folder silently drops the setgid bit (chmod(2)), and
    /// the extracted files would get Haul's own group.
    #[cfg(target_os = "linux")]
    #[test]
    fn asking_for_permissions_keeps_the_folders_setgid_bit() {
        use std::os::unix::fs::{chown, MetadataExt, PermissionsExt};
        const HAUL: u32 = 65534;
        const MEDIA: u32 = 4242;
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir(&staging).unwrap();
        if chown(&staging, Some(HAUL), Some(MEDIA)).is_err() {
            eprintln!("skipped: needs root");
            return;
        }
        let mode = |m| std::fs::Permissions::from_mode(m);
        std::fs::set_permissions(dir.path(), mode(0o755)).unwrap();
        std::fs::set_permissions(&staging, mode(0o2775)).unwrap();
        // Another user for the file accesses of this thread only, as Haul runs in the container.
        let (refused, group) = std::thread::spawn(move || {
            unsafe {
                libc::setfsgid(HAUL);
                libc::setfsuid(HAUL);
            }
            let refused = refuses_permissions(&staging);
            std::fs::write(staging.join("film.mkv"), "x").unwrap();
            assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 1);
            let film = std::fs::metadata(staging.join("film.mkv")).unwrap();
            (refused, film.gid())
        })
        .join()
        .unwrap();
        assert!(!refused);
        assert_eq!(group, MEDIA, "the file got Haul's group, not the folder's");
    }

    #[test]
    fn a_tree_with_a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("ok.txt"), "ok").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/ok.txt"), "ok").unwrap();
        assert!(validate_tree(root, root).is_ok());
        std::os::unix::fs::symlink("/etc", root.join("sub/escape")).unwrap();
        assert!(validate_tree(root, root).is_err());
    }

    #[test]
    fn merge_never_replaces_a_folder_with_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(to.join("x")).unwrap();
        std::fs::write(to.join("x/keep.txt"), "keep").unwrap();
        std::fs::write(from.join("x"), "file").unwrap();
        assert!(merge_into(&from, &to).is_err());
        assert_eq!(
            std::fs::read_to_string(to.join("x/keep.txt")).unwrap(),
            "keep"
        );
    }
}
