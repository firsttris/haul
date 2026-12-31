//! A name the user gives a file that is not finished yet. It is kept apart from the hoster's, which
//! the check, the start of the download and yt-dlp set again, and which tells mirrors and the parts of
//! an archive. While it loads the file is `<id>.part`, so nothing has to stop: the name counts when the
//! file goes to its folder (`worker::finish_file`), with the ending the hoster's name has then.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{bail, Result};

use super::extract::is_archive;
use super::place::is_taken;
use super::Engine;
use crate::db::{self, status, Download, KIND_VIDEO};
use crate::events::View;
use crate::util::sanitize_filename;

/// Bytes, of the 255 most file systems have: a taken name gets a ` (1)`.
const MAX_BYTES: usize = 240;

/// Files on the way to their folder: their names are settled.
#[derive(Default)]
pub(super) struct Names {
    /// Held while a name changes, or is read for the last time.
    change: tokio::sync::Mutex<()>,
    finishing: Mutex<HashSet<i64>>,
}

/// The download cannot be renamed until this is dropped.
pub(super) struct Finishing<'a>(&'a Names, i64);

impl Drop for Finishing<'_> {
    fn drop(&mut self) {
        self.0.finishing.lock().unwrap().remove(&self.1);
    }
}

/// `.mkv` of `Film.mkv`, `.tar.gz` of `Backup.tar.gz`, else empty.
fn ending(name: &str) -> &str {
    let last = |name: &str| {
        let at = name.rfind('.').filter(|at| *at > 0)?;
        let letters = &name[at + 1..];
        let fits = (1..=10).contains(&letters.len());
        (fits && letters.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(at)
    };
    let Some(at) = last(name) else { return "" };
    match last(&name[..at]) {
        Some(tar) if name[tar..at].eq_ignore_ascii_case(".tar") => &name[tar..],
        _ => &name[at..],
    }
}

/// `custom` without `ending`, which the user may have typed too.
fn stem<'a>(custom: &'a str, ending: &str) -> &'a str {
    let at = custom.len().saturating_sub(ending.len());
    let typed = at > 0 && custom.is_char_boundary(at) && custom[at..].eq_ignore_ascii_case(ending);
    if typed {
        &custom[..at]
    } else {
        custom
    }
}

/// `custom` with `ending`; none if nothing of `custom` is left.
fn with_ending(custom: &str, ending: &str) -> Option<String> {
    let stem = stem(custom, ending);
    let room = MAX_BYTES - ending.len();
    let cut = (0..=stem.len().min(room)).rfind(|at| stem.is_char_boundary(*at));
    let stem = stem[..cut.unwrap_or(0)].trim_end_matches([' ', '.']);
    (!stem.is_empty()).then(|| format!("{stem}{ending}"))
}

/// Archives and their parts, also those of a ZIP that others split (`.z01`), which Haul does not
/// extract by itself: 7-Zip looks for them by their names.
fn keeps_name(name: &str) -> bool {
    let part = name
        .rsplit_once('.')
        .and_then(|(_, e)| e.strip_prefix(['z', 'Z']));
    is_archive(name) || part.is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What a file called `hosters` is called with the user's name. Archives and their parts keep theirs,
/// and nothing becomes one: also if the hoster told the real name only after the user's.
pub(super) fn named(custom: Option<&str>, hosters: &str) -> String {
    let named = custom.and_then(|custom| with_ending(custom, ending(hosters)));
    named
        .filter(|named| !keeps_name(hosters) && !keeps_name(named))
        .unwrap_or_else(|| hosters.to_string())
}

impl Download {
    /// A video has a title until yt-dlp is done, no file name: its ending is not known yet.
    fn is_title(&self) -> bool {
        self.kind.as_deref() == Some(KIND_VIDEO) && self.status != status::FINISHED
    }

    /// The ending as far as it is known.
    fn ending(&self) -> &str {
        if self.is_title() {
            ""
        } else {
            ending(&self.name)
        }
    }

    fn named(&self, custom: &str) -> Option<String> {
        with_ending(custom, self.ending())
    }

    /// What the file will be called, as far as that is known.
    pub fn target_name(&self) -> String {
        match &self.custom_name {
            Some(custom) if self.is_title() => {
                self.named(custom).unwrap_or_else(|| self.name.clone())
            }
            custom => named(custom.as_deref(), &self.name),
        }
    }

    /// The same, if the user renamed it.
    pub fn renamed_to(&self) -> Option<String> {
        let renamed = self.custom_name.is_some().then(|| self.target_name());
        renamed.filter(|name| self.is_title() || *name != self.name)
    }
}

impl Engine {
    /// Gives the file another name, without its ending, or with none the hoster's again. `false` if
    /// there is no such download.
    pub async fn rename_download(&self, id: i64, name: Option<&str>) -> Result<bool> {
        let _change = self.names.change.lock().await;
        // First this, then its state: the other way round it could finish in between.
        let finishing = self.names.finishing.lock().unwrap().contains(&id);
        let Some(mut d) = db::get_download(&self.db, id).await? else {
            return Ok(false);
        };
        let Some(package) = db::get_package(&self.db, d.package_id).await? else {
            return Ok(false);
        };
        if d.status == status::FINISHED || finishing {
            bail!(crate::msg!("server_rename_finished", name = d.name));
        }
        if package.collector || d.status == status::CRAWLING {
            bail!(crate::msg!("server_rename_notStarted", name = d.name));
        }
        d.custom_name = match name {
            Some(name) => Self::checked_name(&d, name)?,
            None => None,
        };
        if let Some(name) = d.renamed_to() {
            let dir = self.download_dir(&package, &d);
            // A video's ending is not known: a folder with the title would not be in its way.
            let there = !d.is_title() && is_taken(&dir.join(&name)).await;
            if there || self.others_have(&d, &name, &dir).await? {
                bail!(crate::msg!("server_rename_taken", name = name));
            }
        }
        let renamed = sqlx::query("UPDATE downloads SET custom_name = ? WHERE id = ?")
            .bind(&d.custom_name)
            .bind(id)
            .execute(&self.db)
            .await?;
        self.events.list_changed(View::Queue);
        // Gone meanwhile: deleted, or the mirror of another link.
        Ok(renamed.rows_affected() > 0)
    }

    /// The name to keep; none if it is the hoster's.
    fn checked_name(d: &Download, typed: &str) -> Result<Option<String>> {
        if !d.is_title() && keeps_name(&d.name) {
            bail!(crate::msg!("server_rename_archive", name = d.name));
        }
        let name = sanitize_filename(typed);
        // The cleaned name of `..` is `download`.
        let blank = |c: char| c.is_whitespace() || c == '.';
        let whole = d.named(&name).filter(|_| !typed.chars().all(blank));
        let Some(whole) = whole else {
            bail!(crate::msg!("server_rename_empty"));
        };
        if keeps_name(&whole) {
            bail!(crate::msg!("server_rename_toArchive", name = whole));
        }
        Ok((d.is_title() || whole != d.name).then(|| stem(&name, d.ending()).to_string()))
    }

    /// Whether another file that still loads will have that name in `dir`.
    async fn others_have(&self, d: &Download, name: &str, dir: &Path) -> Result<bool> {
        let others: Vec<Download> =
            sqlx::query_as("SELECT * FROM downloads WHERE id != ? AND status != ?")
                .bind(d.id)
                .bind(status::FINISHED)
                .fetch_all(&self.db)
                .await?;
        for other in others.iter().filter(|o| o.target_name() == name) {
            let package = db::get_package(&self.db, other.package_id).await?;
            if package.is_some_and(|p| self.download_dir(&p, other) == dir) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The download as it is now, whose name stays until the file is in its folder.
    pub(super) async fn begin_finishing(
        &self,
        id: i64,
    ) -> Result<Option<(Download, Finishing<'_>)>> {
        let _change = self.names.change.lock().await;
        self.names.finishing.lock().unwrap().insert(id);
        let finishing = Finishing(&self.names, id);
        Ok(db::get_download(&self.db, id)
            .await?
            .map(|d| (d, finishing)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ending_stays() {
        for (custom, hosters, want) in [
            ("Holiday", "a8f3.mkv", "Holiday.mkv"),
            ("Holiday.mkv", "a8f3.mkv", "Holiday.mkv"),
            ("Holiday.MKV", "a8f3.mkv", "Holiday.mkv"),
            ("Holiday.mp4", "a8f3.mkv", "Holiday.mp4.mkv"),
            ("Vol. 2", "a8f3.mkv", "Vol. 2.mkv"),
            ("Backup", "x.tar.gz", "Backup.tar.gz"),
            ("Linux", "x.torrent", "Linux.torrent"),
            ("Notes", "README", "Notes"),
            ("Notes.txt", "README", "Notes.txt"),
            ("Dot", ".hidden", "Dot"),
            (".mkv", "a.mkv", ".mkv.mkv"),
            ("ü", "a.mkv", "ü.mkv"),
        ] {
            assert_eq!(named(Some(custom), hosters), want, "{custom} for {hosters}");
        }
        assert_eq!(named(None, "a8f3.mkv"), "a8f3.mkv");
    }

    #[test]
    fn archives_keep_their_names_and_nothing_becomes_one() {
        for hosters in [
            "a.part1.rar",
            "a.rar",
            "a.r00",
            "a.7z",
            "a.7z.001",
            "a.zip",
            "a.z01",
        ] {
            assert_eq!(named(Some("Holiday"), hosters), hosters);
        }
        assert_eq!(named(Some("a.zip"), "README"), "README");
        assert_eq!(named(Some("a.7z"), "b.001"), "b.001");
        assert_eq!(named(Some("a.zip"), "b.mkv"), "a.zip.mkv");
    }

    /// Cut off behind a space or a dot, it has none before the ending.
    #[test]
    fn a_cut_name_ends_with_a_letter() {
        let custom = format!("{} . {}", "a".repeat(234), "b".repeat(20));
        assert_eq!(
            named(Some(&custom), "x.mkv"),
            format!("{}.mkv", "a".repeat(234))
        );
    }

    /// It would be the folder itself, or a hidden file.
    #[test]
    fn a_name_of_which_nothing_is_left_is_none() {
        let dots = sanitize_filename(&format!("{}a", ". ".repeat(200)));
        for (custom, hosters) in [
            (dots.as_str(), "README"),
            (&dots, "a.mkv"),
            (". .", "a.mkv"),
        ] {
            assert_eq!(named(Some(custom), hosters), hosters, "{custom}");
        }
    }

    #[test]
    fn a_long_name_fits_into_a_folder() {
        for letter in ["a", "ü", "🎬"] {
            let name = named(Some(&letter.repeat(240)), "a.mkv");
            assert!(name.ends_with(&format!("{letter}.mkv")), "{name}");
            assert!((235..=MAX_BYTES).contains(&name.len()), "{}", name.len());
        }
    }
}
