//! One extractor run with one password: its result checked against the archive's list, with the
//! path-less fallback `unrar e` for paths unrar cannot create or silently truncates.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::attempt::{remove, Failed};
use super::causes::{describe_run, incomplete_line, log_failure, only_permissions_failed, Causes};
use super::contents::{contents_with_password, ArchiveFile, Contents};
use super::full_disk::causes_there;
use super::staging::refuses_permissions;
use super::tools::{
    command, flat_command, password_command, run_tool, Kind, Run, Stopped, Tool, STALLED,
};
use super::verify::{self, State};

/// One extractor with one password. With a `sample` (`Contents`) 7-Zip tries the password on that
/// first.
pub(super) async fn extract_to(
    staging: &Path,
    (tool, archive): (&Tool, &Path),
    pw: &str,
    contents: &Contents,
    cancel: &CancellationToken,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Run, Stopped> {
    if let (Kind::SevenZip, Some(file)) = (tool.kind, contents.sample.as_deref()) {
        let cmd = password_command(tool, archive, pw, file);
        let opened = run_tool(cmd, cancel, STALLED, &mut |_| {}).await?;
        if !opened.ok {
            return Ok(opened);
        }
    }
    let cmd = command(tool, archive, staging, pw, !refuses_permissions(staging));
    run_tool(cmd, cancel, STALLED, on_progress).await
}

/// The archive's files to check an extraction against. A header-encrypted archive has no list
/// before the password, so it is read again with the one that worked.
pub(super) async fn files_for_check(
    archive: &Path,
    contents: &Contents,
    pw: &str,
) -> Option<Vec<ArchiveFile>> {
    match &contents.files {
        Some(files) => Some(files.clone()),
        None if pw.is_empty() => None,
        None => contents_with_password(archive, pw).await.files,
    }
}

/// unrar without archive paths (`e`), into an empty staging folder.
pub(super) async fn extract_flat(
    staging: &Path,
    tool: &Tool,
    archive: &Path,
    pw: &str,
    cancel: &CancellationToken,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Run, Stopped> {
    remove(staging).await;
    tokio::fs::create_dir_all(staging)
        .await
        .map_err(Stopped::Error)?;
    let keep_permissions = !refuses_permissions(staging);
    let cmd = flat_command(tool, archive, staging, pw, keep_permissions);
    run_tool(cmd, cancel, STALLED, on_progress).await
}

/// unrar's exit code 9 with this line is a path it could not create (`<Top (TM)>/... · File
/// exists`), which `unrar e` extracts without paths.
pub(super) fn path_blocked(tool: &Tool, run: &Run) -> bool {
    tool.kind == Kind::Unrar
        && run.code == Some(9)
        && format!("{}\n{}", run.stdout, run.stderr).contains("Cannot create directory")
}

/// How one extractor with one password ended.
pub(super) struct Tried {
    /// The staging folder holds a complete extraction, ready to be moved out.
    pub(super) ready: bool,
    /// What to tell the user when it is not.
    pub(super) line: String,
    pub(super) causes: Causes,
}

/// Retries an incomplete or path-blocked unrar extraction with `unrar e` and checks the result.
async fn recover_pathless(
    staging: &Path,
    tool: &Tool,
    archive: &Path,
    pw: &str,
    listed: Option<&[ArchiveFile]>,
    cancel: &CancellationToken,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<bool, Failed> {
    match extract_flat(staging, tool, archive, pw, cancel, on_progress).await {
        Err(Stopped::Stalled) => Err(Failed::stalled()),
        Err(Stopped::Cancelled) => {
            remove(staging).await;
            Err(Failed::cancelled())
        }
        Ok(flat) if flat.ok || only_permissions_failed(tool, &flat) => {
            let Some(files) = listed else {
                // Files of the same name replace each other, and nobody could tell.
                return Ok(false);
            };
            if verify::check(staging, files) == State::CountOnly {
                let _ = verify::restore_flat(staging, files);
            }
            let state = verify::check(staging, files);
            if state.incomplete() {
                tracing::warn!(
                    archive = %archive.display(),
                    "unrar e did not write the archive's files either"
                );
            }
            Ok(!state.incomplete())
        }
        Ok(flat) => {
            log_failure(archive, tool, &flat);
            Ok(false)
        }
        Err(Stopped::Error(e)) => {
            tracing::warn!(archive = %archive.display(), "unrar e could not start: {e}");
            Ok(false)
        }
    }
}

/// Runs one extractor with one password. A successful run is checked against the archive's
/// listing; unrar's files that are missing or have wrong sizes (or a path error) get a second
/// attempt without archive paths, `unrar e`, and their paths restored from the listing when its
/// names allow it.
pub(super) async fn try_tool(
    staging: &Path,
    tool: &Tool,
    archive: &Path,
    pw: &str,
    contents: &Contents,
    cancel: &CancellationToken,
    on_progress: &mut (dyn FnMut(u8) + Send),
) -> Result<Tried, Failed> {
    let run = extract_to(staging, (tool, archive), pw, contents, cancel, on_progress).await;
    if let Err(Stopped::Stalled) = run {
        // Without waiting: the disk may hang.
        let staging = staging.to_path_buf();
        tokio::spawn(async move { remove(&staging).await });
        return Err(Failed::stalled());
    }
    if matches!(run, Err(Stopped::Cancelled)) {
        remove(staging).await;
        return Err(Failed::cancelled());
    }
    let mut accepted = matches!(&run, Ok(r) if r.ok || only_permissions_failed(tool, r));
    let retry = matches!(&run, Ok(r) if path_blocked(tool, r));
    let listed = if accepted || retry {
        files_for_check(archive, contents, pw).await
    } else {
        None
    };
    let mut incomplete = false;
    if accepted {
        if let Some(files) = &listed {
            if verify::check(staging, files).incomplete() {
                tracing::warn!(
                    archive = %archive.display(),
                    tool = %tool.describe(),
                    "extractor reported success but did not write the archive's files; trying without paths"
                );
                accepted = false;
                incomplete = true;
            }
        }
    }
    if !accepted && (incomplete || retry) && tool.kind == Kind::Unrar {
        accepted = recover_pathless(
            staging,
            tool,
            archive,
            pw,
            listed.as_deref(),
            cancel,
            on_progress,
        )
        .await?;
        if accepted {
            tracing::info!(
                archive = %archive.display(),
                "extract: files recovered without archive paths"
            );
        }
    }
    if accepted {
        return Ok(Tried {
            ready: true,
            line: String::new(),
            causes: Causes::default(),
        });
    }
    Ok(failed_outcome(run, incomplete, tool, archive, staging).await)
}

/// What to record when an attempt left nothing usable in `staging`.
async fn failed_outcome(
    run: Result<Run, Stopped>,
    incomplete: bool,
    tool: &Tool,
    archive: &Path,
    staging: &Path,
) -> Tried {
    if incomplete {
        if let Ok(run) = &run {
            log_failure(archive, tool, run);
        }
        return Tried {
            ready: false,
            line: incomplete_line(tool),
            causes: Causes::default(),
        };
    }
    match run {
        Ok(run) => {
            let causes = causes_there(&run, archive, staging).await;
            log_failure(archive, tool, &run);
            Tried {
                ready: false,
                line: describe_run(tool, &run),
                causes,
            }
        }
        Err(Stopped::Error(e)) => Tried {
            ready: false,
            line: format!("{}: {e}", tool.name()),
            causes: Causes::default(),
        },
        Err(_) => Tried {
            ready: false,
            line: String::new(),
            causes: Causes::default(),
        },
    }
}
