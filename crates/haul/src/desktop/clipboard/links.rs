//! Which links of a copied text Haul takes: those a hoster plugin answers for, as the Linksammler
//! assigns them, once. The text itself is never kept: only a hash of the last one, so the same
//! copy seen twice in a row is taken once.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use crate::db::Db;

/// The most text one copy may hold; a longer one (a whole document) is not looked through.
pub const MAX_TEXT: usize = 256 * 1024;

/// The links of `text` that a hoster plugin takes, in their order, each once. Everything else
/// (words, passwords, links no plugin knows) is dropped here.
pub fn hoster_links(text: &str, has_plugin: impl Fn(&str) -> bool) -> Vec<String> {
    if text.len() > MAX_TEXT {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    // A link right inside brackets: "Mirror (https://host/file)"
    let words: Vec<&str> = text
        .split(char::is_whitespace)
        .map(|w| w.trim_start_matches(['(', '[']))
        .collect();
    crate::engine::parse_links(&words.join("\n"))
        .into_iter()
        // A link at the end of a sentence or in brackets: "… under https://host/file."
        .map(|l| {
            l.trim_end_matches(['.', ',', ')', ']', '!', '?', ':'])
                .to_string()
        })
        .filter(|l| has_plugin(l) && seen.insert(l.clone()))
        .collect()
}

/// Remembers the last copy by its hash: the clipboard announces the same contents again when
/// another program takes it over or a selection is made twice.
#[derive(Default)]
pub struct LastCopy(Option<[u8; 32]>);

impl LastCopy {
    /// Whether `text` differs from the copy before; it is the last copy from now on.
    pub fn is_new(&mut self, text: &str) -> bool {
        let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        let new = self.0 != Some(hash);
        self.0 = Some(hash);
        new
    }
}

/// The links Haul does not know yet: not in the Linksammler, the queue or among the finished
/// downloads. Links Haul shows or hands out itself are known, so copying one back is no new link.
pub async fn unknown(db: &Db, links: Vec<String>) -> anyhow::Result<Vec<String>> {
    let mut new = Vec::with_capacity(links.len());
    for link in links {
        let known: Option<i64> =
            sqlx::query_scalar("SELECT 1 FROM downloads WHERE url = ? LIMIT 1")
                .bind(&link)
                .fetch_optional(db)
                .await?;
        if known.is_none() {
            new.push(link);
        }
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rapidgator(url: &str) -> bool {
        url.contains("rapidgator.net/file/") || url.contains("gofile.io/d/")
    }

    #[test]
    fn takes_only_links_a_plugin_answers_for() {
        let text = "Teil 1: https://rapidgator.net/file/abc/Film.part1.rar\n\
                    Teil 2: https://rapidgator.net/file/def/Film.part2.rar, Passwort: hunter2\n\
                    Mehr unter https://example.org/blog und https://gofile.io/d/AbC123.";
        assert_eq!(
            hoster_links(text, rapidgator),
            [
                "https://rapidgator.net/file/abc/Film.part1.rar",
                "https://rapidgator.net/file/def/Film.part2.rar",
                "https://gofile.io/d/AbC123"
            ]
        );
    }

    #[test]
    fn plain_text_and_passwords_give_nothing() {
        for text in [
            "hunter2",
            "correct horse battery staple",
            "",
            "ftp://x/y",
            "rapidgator.net/file/abc",
        ] {
            assert!(hoster_links(text, |_| true).is_empty(), "{text}");
        }
        assert!(hoster_links("https://example.org/file.zip", rapidgator).is_empty());
    }

    #[test]
    fn a_link_right_inside_brackets_is_taken() {
        let text = "Mirror (https://rapidgator.net/file/abc/a.rar), [https://gofile.io/d/AbC123]";
        assert_eq!(
            hoster_links(text, rapidgator),
            [
                "https://rapidgator.net/file/abc/a.rar",
                "https://gofile.io/d/AbC123"
            ]
        );
    }

    #[test]
    fn the_same_link_twice_in_one_copy_is_taken_once() {
        let text = "https://rapidgator.net/file/abc/a.rar https://rapidgator.net/file/abc/a.rar";
        assert_eq!(hoster_links(text, rapidgator).len(), 1);
    }

    #[test]
    fn a_huge_copy_is_not_looked_through() {
        let text = format!(
            "https://rapidgator.net/file/abc/a.rar {}",
            "x".repeat(MAX_TEXT)
        );
        assert!(hoster_links(&text, rapidgator).is_empty());
    }

    #[test]
    fn the_same_copy_twice_in_a_row_counts_once() {
        let mut last = LastCopy::default();
        assert!(last.is_new("https://rapidgator.net/file/abc"));
        assert!(!last.is_new("https://rapidgator.net/file/abc"));
        assert!(last.is_new("something else"));
        assert!(last.is_new("https://rapidgator.net/file/abc"));
    }
}
