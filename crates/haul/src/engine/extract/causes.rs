//! Why an extractor failed, as far as its output tells, and the message for the UI.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::tools::{Kind, Run, Tool};
use super::volumes::archive_set;

/// What went wrong in a failed run, as far as it can be told from the output.
#[derive(Default, Clone, Copy)]
pub(super) struct Causes {
    pub(super) crashed: bool,
    pub(super) wrong_password: bool,
    pub(super) unsupported: bool,
    /// The output sounds like a full disk; names in it can too, so [`disk_full`] decides.
    pub(super) maybe_full: bool,
    /// The disk is full.
    pub(super) no_space: bool,
    pub(super) damaged: bool,
}

impl Causes {
    pub(super) fn add(&mut self, other: Causes) {
        self.crashed |= other.crashed;
        self.wrong_password |= other.wrong_password;
        self.unsupported |= other.unsupported;
        self.no_space |= other.no_space;
        self.maybe_full |= other.maybe_full;
        self.damaged |= other.damaged;
    }

    /// unar can call a wrong password damage.
    pub(super) fn as_told_by(self, tool: &Tool) -> Self {
        Self {
            damaged: self.damaged && tool.kind != Kind::Unar,
            ..self
        }
    }

    /// Damaged for certain: with a wrong password every extractor names the password too, also
    /// for a RAR4, where it can only tell by the checksum ("Corrupt file or wrong password").
    pub(super) fn only_damaged(self) -> bool {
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

/// What the extractor itself says: its errors in lower case without the archive's path and the
/// names behind 7-Zip's reasons (`ERROR: CRC Failed : film.mkv`). The uploader chooses those, and
/// the comment on stdout, where nothing is that 7-Zip and unrar do not say on stderr too.
fn own_words(run: &Run, archive: &Path) -> String {
    let path = archive.to_string_lossy().to_lowercase();
    let mut words = String::new();
    for line in errors(run).to_lowercase().replace(&path, "").lines() {
        let reason = line.split(" : ").next();
        let reason = reason.filter(|_| line.starts_with("error: "));
        words.push_str(reason.unwrap_or(line));
        words.push('\n');
    }
    words
}

fn errors(run: &Run) -> &str {
    match run.stderr.is_empty() {
        true => &run.stdout,
        false => &run.stderr,
    }
}

/// Whether the disk has no room for the archive: next to nothing is free after the run that failed,
/// whose output is still in `staging`, or (unrar removes the file it could not write) less than the
/// archive itself takes, which is about the least that comes out of it.
fn disk_full(archive: &Path, staging: &Path) -> bool {
    let Some(space) = crate::disk::space(staging) else {
        return false;
    };
    let dir = archive.parent().unwrap_or(staging);
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let set = archive_set(&crate::files::file_names(dir), &name);
    let volumes = set.map(|(_, volumes)| volumes).unwrap_or_default();
    let packed: u64 = volumes
        .iter()
        .filter_map(|v| std::fs::metadata(dir.join(v)).ok())
        .map(|m| m.len())
        .sum();
    let free = space.usable();
    free == 0 || free + occupied_below(staging) < packed
}

fn occupied_below(dir: &Path) -> u64 {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|e| match e.file_type().is_ok_and(|t| t.is_dir()) {
            true => occupied_below(&e.path()),
            false => crate::disk::occupied(&e.path()),
        })
        .sum()
}

/// [`causes`], with a look at the disk where the output sounds like a full one.
pub(super) async fn causes_there(run: &Run, archive: &Path, staging: &Path) -> Causes {
    let mut causes = causes(run, archive);
    if causes.maybe_full {
        let (archive, staging) = (archive.to_path_buf(), staging.to_path_buf());
        let look = tokio::task::spawn_blocking(move || disk_full(&archive, &staging));
        causes.no_space = look.await.unwrap_or(false);
    }
    causes
}

fn causes(run: &Run, archive: &Path) -> Causes {
    let text = own_words(run, archive);
    let all = errors(run).to_lowercase();
    // unrar asks what to do now, gets no answer and ends with 255.
    let not_written = all.contains("write error in the file");
    // p7zip only says E_FAIL.
    let full = ["no space left", "disk full", "not enough space", "e_fail"];
    Causes {
        // A shell reports a signal as 128 + n (139 = segfault).
        crashed: run.signal.is_some() || (run.code.is_some_and(|c| c > 128) && !not_written),
        // Any mention of a password, like pyLoad's UnRar extractor (`_RE_BADPWD = "password"`):
        // unrar says "The specified password is incorrect." or "wrong password", 7-Zip "Wrong
        // password", unar "requires a password".
        wrong_password: text.contains("password") || text.contains("encrypted file"),
        unsupported: text.contains("unsupported method") || text.contains("is not supported"),
        maybe_full: not_written || full.iter().any(|f| all.contains(f)),
        no_space: false,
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
pub(super) fn only_permissions_failed(tool: &Tool, run: &Run) -> bool {
    let mut lines = run.stderr.lines().peekable();
    tool.kind == Kind::SevenZip
        && run.code == Some(2)
        && lines.peek().is_some()
        && lines.all(|l| l.starts_with("ERROR: Cannot set file attribute : errno=1 :"))
}

/// One line for a failed run: the tool, how it ended and its error lines.
pub(super) fn describe_run(tool: &Tool, run: &Run) -> String {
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

pub(super) fn log_failure(archive: &Path, tool: &Tool, run: &Run) {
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

/// The error for the UI: what to do about it (most likely cause first), then what each
/// extractor said.
pub(super) fn failure_message(
    rar: bool,
    has_unrar: bool,
    found: Causes,
    failures: Vec<String>,
) -> String {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const SEVEN: Tool = Tool {
        kind: Kind::SevenZip,
        path: PathBuf::new(),
    };

    fn run(code: Option<i32>, signal: Option<i32>, stdout: &str, stderr: &str) -> Run {
        Run {
            ok: false,
            code,
            signal,
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn causes_of(run: &Run) -> Causes {
        causes(run, Path::new("/done/Film.7z"))
    }

    /// The uploader chooses the names in the output and the comment 7-Zip prints on stdout.
    #[test]
    fn only_the_extractors_own_words_count() {
        let archive = Path::new("/done/Password/Data error.7z");
        let info = "Extracting archive: /done/Password/Data error.7z\n--\n\
                    Comment = Hello\nPassword: site.org\nNo space left on device";
        for (line, damaged) in [
            ("ERROR: Unsupported Method : data error.mkv", false),
            ("ERROR: CRC Failed : password.txt", true),
            ("film.bin             - checksum error", true),
            ("ERROR: /done/Password/Data error.7z", false),
        ] {
            let c = causes(&run(Some(2), None, info, line), archive);
            assert_eq!((c.wrong_password, c.damaged), (false, damaged), "{line}");
            assert!(!c.maybe_full, "{line}");
        }
    }

    /// What 7-Zip 23.01, p7zip 16.02 and unrar 6.11 and 7.00 say on a full disk. A name can say
    /// so as well: it counts only if the disk is full.
    #[tokio::test]
    async fn a_full_disk_counts_only_if_it_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("Film.rar");
        for full in [false, true] {
            // Larger than any disk, with holes.
            let file = std::fs::File::create(&archive).unwrap();
            file.set_len(if full { 8 << 40 } else { 1 }).unwrap();
            for (code, line) in [
                (2, "System ERROR:\nerrno=28 : No space left on device"),
                (2, "ERROR: E_FAIL"),
                (
                    255,
                    "No space left on deviceWrite error in the file a [R]etry, [A]bort",
                ),
                (
                    255,
                    "Inappropriate ioctl for deviceWrite error in the file a [R]etry, [A]bort",
                ),
                (3, "Disk full.mkv             - checksum error"),
            ] {
                let run = run(Some(code), None, "", line);
                let c = causes_there(&run, &archive, dir.path()).await;
                assert_eq!(c.no_space, full, "{line}");
                assert!(!c.crashed, "{line}");
            }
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

    /// 7-Zip 23.01's RAR module crashing: only the archive info on stdout, no error line.
    #[test]
    fn crash_names_the_signal_and_recommends_unrar_for_rar() {
        let r = run(
            None,
            Some(11),
            "Extracting archive: a.rar\nType = Rar\nSolid = -\nBlocks = 125\nMultivolume = -\nVolumes = 1",
            "",
        );
        let c = causes_of(&r);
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
        assert!(causes_of(&run(Some(139), None, "", "")).crashed);
    }

    #[test]
    fn error_lines_come_from_stderr_and_error_like_stdout() {
        let r = run(
            Some(2),
            None,
            "Type = 7z\nSolid = +\nSub items Errors: 1\nArchives with Errors: 1",
            "ERROR: Data Error in encrypted file. Wrong password? : film.mkv",
        );
        let c = causes_of(&r);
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
                causes_of(&run(Some(11), None, "", out)).wrong_password,
                "{out}"
            );
        }
        assert!(!causes_of(&run(Some(2), None, "", "Unexpected end of archive")).wrong_password);
    }
}
