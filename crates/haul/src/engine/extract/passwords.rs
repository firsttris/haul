//! The passwords for an archive: the known ones in their order, the question, the saved list.

use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;

use super::attempt::{extract_one, remove, Failed, Opened};
use super::contents::{contents, Contents};
use super::queue::Job;
use super::staging::staging_dir;
use crate::db;
use crate::engine::Engine;
use crate::events::Topic;

/// What the archives of one extraction learn from each other.
pub(in crate::engine) struct Attempts {
    pub(in crate::engine) job: Job,
    /// The password that opened the last archive.
    pub(super) last_success: Option<String>,
    /// Nobody answered the question for a password: the next archive does not ask again.
    pub(super) unanswered: bool,
    /// The next archive would fail like the last one (`Failed::ends_run`).
    pub(in crate::engine) hopeless: bool,
}

impl Attempts {
    pub(in crate::engine) fn new(job: Job) -> Self {
        Self {
            job,
            last_success: None,
            unanswered: false,
            hopeless: false,
        }
    }

    async fn look_into(&self, archive: &Path) -> Result<Contents, Failed> {
        let Ok(_turn) = self.job.turn().await else {
            return Err(Failed::cancelled());
        };
        let list = self.job.or_cancelled(contents(archive)).await;
        list.map_err(|_| Failed::cancelled())
    }

    /// Tries the passwords when it is this archive's turn.
    async fn try_all(
        &self,
        archive: &Path,
        dir: &Path,
        passwords: &[String],
        contents: &Contents,
        on_progress: &mut (dyn FnMut(u8) + Send),
    ) -> Result<Opened, Failed> {
        let Ok(_turn) = self.job.turn().await else {
            return Err(Failed::cancelled());
        };
        let sample = contents.sample.as_deref();
        extract_one(
            archive,
            dir,
            passwords,
            sample,
            &self.job.cancel,
            on_progress,
        )
        .await
    }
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
pub(super) fn candidates(package: &[String], archive_file: &str, list: &[String]) -> Vec<String> {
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

pub(in crate::engine) fn package_passwords(package: Option<&db::Package>) -> Vec<String> {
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

impl Engine {
    /// One archive set in `dir`: the known passwords first, then, if none opens it and asking
    /// is on, the user (JD: ExtractionController `PASSWORD_NEEDED_TO_CONTINUE`, answered by
    /// ExtractPasswordDialog in ExtractionListenerList). JD asks once; Haul asks again after a
    /// wrong answer, up to three times like for download passwords. The password that opened
    /// it goes to the front of the archive password list (JD ExtractionExtension.addPassword).
    /// Returns what came out of the archive.
    pub(super) async fn extract_archive(
        &self,
        dir: &Path,
        file: &str,
        package: Option<&db::Package>,
        package_passwords: &[String],
        attempts: &mut Attempts,
        on_progress: &mut (dyn FnMut(u8) + Send),
    ) -> Result<Vec<String>, Failed> {
        let archive = dir.join(file);
        let contents = attempts.look_into(&archive).await?;
        // What a killed Haul left of this archive would take its room.
        remove(&staging_dir(&archive, dir)).await;
        self.fits_into(dir, &contents).await?;
        let mut known = candidates(package_passwords, file, &self.archive_passwords().await);
        prefer_success(&mut known, attempts.last_success.as_deref());
        let mut failed = match attempts
            .try_all(&archive, dir, &known, &contents, on_progress)
            .await
        {
            Ok(opened) => return Ok(self.opened(opened, attempts).await),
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
            let asked = asker.ask_archive_password(file, name, attempt > 0);
            let pw = match attempts.job.or_cancelled(asked).await {
                Err(_) => return Err(Failed::cancelled()),
                Ok(Ok(pw)) => pw,
                // Cancelled or no answer in time: the failure as it was.
                Ok(Err(_)) => {
                    attempts.unanswered = true;
                    break;
                }
            };
            match attempts
                .try_all(
                    &archive,
                    dir,
                    std::slice::from_ref(&pw),
                    &contents,
                    on_progress,
                )
                .await
            {
                Ok(opened) => return Ok(self.opened(opened, attempts).await),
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

    async fn opened(&self, opened: Opened, attempts: &mut Attempts) -> Vec<String> {
        self.remember_archive_password(&opened.password).await;
        if !opened.password.is_empty() {
            attempts.last_success = Some(opened.password);
        }
        opened.names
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
