//! New links: splitting the pasted text, naming the package, storing it.

use std::sync::Arc;

use anyhow::{anyhow, Result};

use super::check::Which;
use super::crawl::Rename;
use super::Engine;
use crate::db::{self, status};
use crate::events::View;
use crate::util::{self, now_ms};

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddLinks {
    pub links: String,
    /// Add the links to this existing package instead of making a new one.
    pub package_id: Option<i64>,
    pub package_name: Option<String>,
    pub target_dir: Option<String>,
    /// Queue immediately instead of keeping the links in the Linksammler.
    pub start: bool,
    /// Who adds the links: the name of a program (`quasarr`), or one of Haul's own (`manual`,
    /// `cnl`, `extension`, `clipboard`); none is `manual`.
    pub source: Option<String>,
    pub source_page: Option<String>,
    /// The program's category for the package, to tell its packages apart by.
    pub category: Option<String>,
    /// The program's own id for the package. Haul returns it and does not check for duplicates.
    pub external_id: Option<String>,
    /// Archive passwords, one per line.
    pub passwords: Option<String>,
    /// Password of protected files or folders (JD's Linkgrabber "Download password"); plugins
    /// get it through `ctx.password`.
    pub download_password: Option<String>,
    /// The Linksammler's one password field: usually one password covers the protected
    /// download and the archive, so it serves as both (download password and the first archive
    /// password) wherever those are not given on their own.
    pub password: Option<String>,
    /// The proxy profile the package's downloads go through: `0` is direct, none takes the
    /// default profile of the settings.
    pub proxy: Option<i64>,
    /// The extraction settings for this package alone, so a program can choose them without
    /// changing the user's; none follows the setting of the same name.
    pub auto_extract: Option<bool>,
    pub delete_archives: Option<bool>,
    pub remove_archive_downloads: Option<bool>,
    pub ask_archive_password: Option<bool>,
}

const MAX_CATEGORY: usize = 64;

const MAX_EXTERNAL_ID: usize = 200;

impl Engine {
    /// Stores the links right away and returns. Folder links (plugins with `crawl`) are
    /// expanded afterwards in the background, so a slow crawl never holds up the request:
    /// Click'n'Load forwarders give up after a while, and a dropped request would lose the links.
    #[expect(clippy::too_many_lines, reason = "older than the check, to be split")]
    pub async fn add_links(self: &Arc<Self>, mut req: AddLinks) -> Result<i64> {
        if let Some(pw) = req.password.take().filter(|p| !p.trim().is_empty()) {
            let pw = pw.trim().to_string();
            if req
                .download_password
                .as_deref()
                .is_none_or(|p| p.is_empty())
            {
                req.download_password = Some(pw.clone());
            }
            req.passwords = Some(
                match req.passwords.take().filter(|p| !p.trim().is_empty()) {
                    Some(list) if list.lines().any(|l| l.trim() == pw) => list,
                    Some(list) => format!("{pw}\n{list}"),
                    None => pw,
                },
            );
        }
        let mut links = parse_links(&req.links);
        if links.is_empty() {
            return Err(anyhow!(crate::msg!("server_links_noneValid")));
        }
        let existing = match req.package_id {
            Some(id) => Some(
                db::get_package(&self.db, id)
                    .await?
                    .ok_or_else(|| anyhow!(crate::msg!("server_package_notFound")))?,
            ),
            None => None,
        };
        if let Some(pkg) = &existing {
            let known = super::mirror::links_of_package(&self.db, pkg.id).await?;
            links.retain(|l| !known.contains(l));
            if links.is_empty() {
                return Ok(pkg.id);
            }
        }
        let names: Vec<String> = links
            .iter()
            .map(|l| util::filename_from_url(l).unwrap_or_else(|| "download".into()))
            .collect();
        let category = label(req.category, MAX_CATEGORY)?;
        let external_id = label(req.external_id, MAX_EXTERNAL_ID)?;
        let given_name = req.package_name.filter(|n| !n.trim().is_empty());
        let named_by_user = given_name.is_some();
        let name = given_name.unwrap_or_else(|| guess_package_name(&names));
        let given_dir = req.target_dir.filter(|d| !d.trim().is_empty());
        let dir_by_user = given_dir.is_some();
        let target_dir = given_dir
            .map(|d| util::sanitize_rel_dir(&d))
            .unwrap_or_else(|| util::sanitize_filename(&name));
        // Click'n'Load is open to every web page the user visits: its links reach the server
        // without the user's doing. A direct link is probed with a request from the server's
        // network (to anything, `http://192.168.1.1/…` included), so those wait until the user
        // checks or starts the package; hoster links only go to their plugin's hoster.
        let probe_direct = req.source.as_deref() != Some("cnl");
        let proxy_id = match existing {
            Some(_) => None,
            None => self.choose_proxy(req.proxy).await?,
        };
        let collector = existing.as_ref().map_or(!req.start, |p| p.collector);
        let started = !collector;
        let existing_started = existing.is_some() && started;
        let now = now_ms();
        let mut tx = self.db.begin().await?;
        let pkg_id: i64 = match &existing {
            Some(pkg) => pkg.id,
            None => sqlx::query_scalar(
                "INSERT INTO packages(name, target_dir, source, source_page, passwords, collector, proxy_id,
                 auto_extract, delete_archives, remove_archive_downloads, ask_archive_password,
                 category, external_id, created_at)
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
            )
            .bind(&name)
            .bind(&target_dir)
            .bind(req.source.as_deref().unwrap_or("manual"))
            .bind(&req.source_page)
            .bind(req.passwords.as_deref().filter(|p| !p.trim().is_empty()))
            .bind(!req.start)
            .bind(proxy_id)
            .bind(req.auto_extract)
            .bind(req.delete_archives)
            .bind(req.remove_archive_downloads)
            .bind(req.ask_archive_password)
            .bind(category)
            .bind(external_id)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?,
        };
        let mut crawls = false;
        let password = req.download_password.as_deref().filter(|p| !p.is_empty());
        for (link, fname) in links.iter().zip(names) {
            let plugin = self.plugins.find_for(link);
            let crawl = plugin.as_ref().is_some_and(|p| p.crawls(link));
            crawls |= crawl;
            let status = if crawl {
                status::CRAWLING
            } else if started {
                status::QUEUED
            } else {
                status::COLLECTED
            };
            // Links added to a started package wait for the check that names them, so mirrors
            // of its files are grouped before any of the new links loads.
            let hold = existing.is_some() && started;
            sqlx::query(
                "INSERT INTO downloads(package_id, url, plugin_id, status, name, password, hold, created_at)
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(pkg_id)
            .bind(link)
            .bind(plugin.map(|p| p.id.clone()))
            .bind(status)
            .bind(fname)
            .bind(password)
            .bind(hold)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.events.list_changed(View::of(collector));
        if started {
            self.wake();
        }
        let rename = Rename {
            name: (existing.is_none() && !named_by_user).then(|| name.clone()),
            dir: (existing.is_none() && !dir_by_user).then(|| target_dir.clone()),
        };
        let this = self.clone();
        // A task of its own: it must not end with the request that added the links.
        tokio::spawn(async move {
            if crawls {
                this.crawl_for_queue(pkg_id, rename).await;
            }
            // Links added to a started package are checked (with the package's links still
            // without a size) so that mirrors can be grouped before the new ones load. Those of a
            // new package load meanwhile; the time left needs the size of the ones that wait.
            let which = match (existing_started, started) {
                (true, _) => Which::NewAndSizeless,
                (false, _) => Which::New {
                    probe_direct: probe_direct && !started,
                },
            };
            if let Err(e) = this.check_downloads(pkg_id, which).await {
                tracing::warn!("online check: {e:#}");
            }
        });
        Ok(pkg_id)
    }
}

/// A label a program gives its package, trimmed; an empty one is none.
fn label(value: Option<String>, max: usize) -> Result<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    let value = value.trim();
    if value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(anyhow!(crate::msg!("server_links_labelInvalid", max = max)));
    }
    Ok(Some(value.to_string()).filter(|v| !v.is_empty()))
}

/// Extracts http(s) links from free text, one per whitespace-separated token, deduplicated.
pub fn parse_links(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    // Control characters separate too: decrypted Click'n'Load payloads end in padding bytes.
    text.split(|c: char| {
        c.is_whitespace() || c.is_control() || c == '"' || c == '\'' || c == '<' || c == '>'
    })
    .map(|t| t.trim_matches(|c: char| c == ',' || c == ';'))
    .filter(|t| t.starts_with("http://") || t.starts_with("https://"))
    .filter(|t| url::Url::parse(t).is_ok())
    .filter(|t| seen.insert(t.to_string()))
    .map(str::to_string)
    .collect()
}

/// `Foo.part1.rar`, `Foo.part2.rar` → `Foo`; mixed files → `first (+n)`.
pub fn guess_package_name(names: &[String]) -> String {
    static TYPE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(\.part\d+)?\.(rar|zip|7z|r\d\d|\d{3}|iso|mkv|mp4|avi|bin|tar|gz)$")
            .unwrap()
    });
    let stems: Vec<String> = names
        .iter()
        .map(|n| TYPE.replace(n, "").to_string())
        .collect();
    if let Some(first) = stems.first() {
        if !first.is_empty() && stems.iter().all(|s| s == first) {
            return first.clone();
        }
    }
    match stems.first() {
        Some(first) if !first.is_empty() => format!("{first} (+{})", stems.len() - 1),
        _ => "Neues Paket".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_and_names() {
        let l = parse_links(
            "foo https://a.com/x.rar\nhttps://a.com/x.rar, http://b.org/y ftp://c <https://d.io/z>",
        );
        assert_eq!(
            l,
            vec!["https://a.com/x.rar", "http://b.org/y", "https://d.io/z"]
        );
        assert_eq!(
            guess_package_name(&["Foto.part1.rar".into(), "Foto.part2.rar".into()]),
            "Foto"
        );
        assert_eq!(
            guess_package_name(&["a.iso".into(), "b.iso".into()]),
            "a (+1)"
        );
    }
}
