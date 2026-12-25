//! Extracting one archive, with the passwords and extractors there are.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::causes::{describe_run, failure_message, log_failure, only_permissions_failed, Causes};
use super::full_disk::causes_there;
use super::staging::{refuses_permissions, staging_dir, validate_and_merge};
use super::tools::{
    available_tools, command, is_rar, password_command, run_tool, Kind, Run, Stopped, Tool, STALLED,
};

/// Why an archive could not be extracted: the message for the UI, and whether a password
/// is what is missing (then another one may still open it).
#[derive(Debug)]
pub(super) struct Failed {
    pub(super) message: String,
    pub(super) wrong_password: bool,
    /// The next archive would fail the same way: no extractor, or the disk is full.
    pub(super) ends_run: bool,
}

impl Failed {
    fn ending_the_run(message: String) -> Self {
        Self {
            message,
            wrong_password: false,
            ends_run: true,
        }
    }

    /// Its package was deleted or Haul ends; nobody reads the message.
    pub(super) fn cancelled() -> Self {
        Self::ending_the_run("cancelled".into())
    }

    /// Most likely the disk hangs, and with it the next archive.
    fn stalled() -> Self {
        let minutes = STALLED.as_secs() / 60;
        let detail = crate::msg!("server_extract_stalled", minutes = minutes);
        Self::ending_the_run(crate::msg!("server_extract_failed", detail = detail))
    }
}

/// An archive that could be extracted.
#[derive(Debug)]
pub(super) struct Opened {
    /// The one that opened it (`""`: none).
    pub(super) password: String,
    /// What came out of it, as named in the folder.
    pub(super) names: Vec<String>,
}

/// Off the async runtime: removing a large extraction takes a while.
pub(super) async fn remove(dir: &Path) {
    let dir = dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
}

/// Moves what was extracted into the folder; its names there.
async fn move_out(staging: &Path, dest: &Path) -> Result<Vec<String>, Failed> {
    let (from, to) = (staging.to_path_buf(), dest.to_path_buf());
    let moved = tokio::task::spawn_blocking(move || validate_and_merge(&from, &to)).await;
    let moved = moved.map_err(std::io::Error::other).and_then(|r| r);
    moved.map_err(|e| Failed {
        message: crate::msg!("server_extract_notMoved", error = e),
        wrong_password: false,
        ends_run: false,
    })
}

/// One extractor with one password. With a `sample` (`Contents`) 7-Zip tries the password on that
/// first.
async fn extract_to(
    staging: &Path,
    (tool, archive): (&Tool, &Path),
    (pw, sample): (&str, Option<&str>),
    cancel: &CancellationToken,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Run, Stopped> {
    if let (Kind::SevenZip, Some(file)) = (tool.kind, sample) {
        let cmd = password_command(tool, archive, pw, file);
        let opened = run_tool(cmd, cancel, STALLED, &mut |_| {}).await?;
        if !opened.ok {
            return Ok(opened);
        }
    }
    let cmd = command(tool, archive, staging, pw, !refuses_permissions(staging));
    run_tool(cmd, cancel, STALLED, on_progress).await
}

/// Tries `candidates` in order (`""`: no password) with each extractor.
///
/// Every attempt extracts into `staging_dir` first, and only a successful one is moved into
/// `dest`. 7-Zip with a wrong password leaves empty files behind (ZIP), and with `-y` it would
/// empty files an earlier extraction put there; a damaged archive leaves half files. None of
/// that reaches the folder now.
pub(super) async fn extract_one(
    archive: &Path,
    dest: &Path,
    candidates: &[String],
    sample: Option<&str>,
    cancel: &CancellationToken,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Opened, Failed> {
    // unrar handles RAR best (RAR5, volumes); 7-Zip builds without the RAR codec cannot.
    let tools: Vec<Tool> = available_tools()
        .into_iter()
        .filter(|t| t.kind != Kind::Unrar || is_rar(archive))
        .collect();
    if tools.is_empty() {
        let message = crate::msg!("server_extract_noTool");
        return Err(Failed::ending_the_run(message));
    }
    // Per tool, its first failure (without password) says the most; the others add causes.
    let mut failures: Vec<(Kind, String)> = Vec::new();
    let mut found = Causes::default();
    let staging = staging_dir(archive, dest);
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
            let (what, how) = ((tool, archive), (pw.as_str(), sample));
            let run = extract_to(&staging, what, how, cancel, on_progress).await;
            if let Err(Stopped::Stalled) = run {
                // Without waiting: the disk may hang.
                tokio::spawn(async move { remove(&staging).await });
                return Err(Failed::stalled());
            }
            if matches!(&run, Ok(r) if r.ok || only_permissions_failed(tool, r)) {
                let moved = move_out(&staging, dest).await;
                remove(&staging).await;
                let password = pw.clone();
                return moved.map(|names| Opened { password, names });
            }
            let line = match run {
                Ok(run) => {
                    let c = causes_there(&run, archive, &staging).await;
                    found.add(c);
                    round.add(c.as_told_by(tool));
                    log_failure(archive, tool, &run);
                    describe_run(tool, &run)
                }
                Err(Stopped::Error(e)) => format!("{}: {e}", tool.name()),
                Err(_) => {
                    remove(&staging).await;
                    return Err(Failed::cancelled());
                }
            };
            remove(&staging).await;
            if !failures.iter().any(|(k, _)| *k == tool.kind) {
                failures.push((tool.kind, line));
            }
            if round.no_space {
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
        wrong_password: found.wrong_password && !found.no_space,
        ends_run: found.no_space,
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::super::PATH_LOCK;
    use super::*;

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
        let err = extract_one(
            &archive,
            &out,
            &none,
            None,
            &Default::default(),
            &mut |_| {},
        )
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
            extract_one(&archive, &out, &none, None, &Default::default(), &mut |p| {
                seen.push(p)
            })
            .await
            .unwrap()
            .password,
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
        let err = extract_one(&rar, &out, &none, None, &Default::default(), &mut |_| {})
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

        let err = extract_one(
            &archive,
            &dest,
            &["".into(), "wrong".into()],
            None,
            &Default::default(),
            &mut |_| {},
        )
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
        let opened = extract_one(
            &archive,
            &dest,
            &["wrong".into(), "secret".into()],
            None,
            &Default::default(),
            &mut |_| {},
        )
        .await
        .unwrap();
        assert_eq!(opened.password, "secret");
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
}
