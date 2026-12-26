//! What is in an archive, before anything is extracted: whether it fits on the disk, and a small
//! file to try passwords on.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use super::attempt::Failed;
use super::tools::{available_tools, is_rar, new_command, Kind, Tool};
use crate::disk::human;
use crate::engine::Engine;

/// A list that takes longer is done without.
const LIST_TIME: Duration = Duration::from_secs(60);
/// A larger file would take as long as the archive itself.
const SMALL: u64 = 16 << 20;

/// A file in the archive's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ArchiveFile {
    pub(super) name: String,
    pub(super) size: u64,
}

/// Empty where the archive does not tell, e.g. because its names are encrypted, or where its list
/// cannot be trusted.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Contents {
    size: Option<u64>,
    /// A small file whose password 7-Zip can check alone. In a 7z that only stores its files a wrong
    /// password shows at the end of each: all of the archive is written before. (Compressed data
    /// or a ZIP fails at once.)
    pub(super) sample: Option<String>,
    /// The regular files the list names, with their sizes. `None` where the list is unknown or
    /// not to be trusted: an extraction cannot be checked against it then.
    pub(super) files: Option<Vec<ArchiveFile>>,
}

/// Reads the list of 7-Zip (`l -slt`) or unrar (`lt`) line by line.
#[derive(Default)]
struct List {
    /// Past the header.
    files: bool,
    /// The archive or a file in it has a comment. It can look like the list, so nothing is
    /// believed.
    comment: bool,
    solid: bool,
    name: String,
    /// By name: unrar lists a file once per volume it is in.
    sizes: HashMap<String, u64>,
    size: u64,
    encrypted: bool,
    /// The entry being read is marked as a folder before its size line (a .7z: `Attributes`).
    folder: bool,
    sample: Option<(u64, String)>,
}

impl List {
    fn line(&mut self, line: &str) {
        // Spaces at the end belong to the name.
        let line = line.trim_end_matches(['\r', '\n']).trim_start();
        if !self.files {
            self.comment |= line.starts_with("Comment =") || line == "Archive comment:";
            self.solid |= line == "Solid = +";
            self.files = line == "----------" || line.starts_with("Details: ");
            return;
        }
        // unrar shows it again for each volume; 7-Zip puts one of several lines in braces.
        self.comment |= line == "Archive comment:" || line == "{";
        if let Some((key, value)) = [" = ", ": "]
            .iter()
            .filter_map(|s| line.split_once(s))
            .min_by_key(|(k, _)| k.len())
        {
            match key {
                "Path" | "Name" => {
                    self.name = value.to_string();
                    self.encrypted = false;
                    self.folder = false;
                    self.size = 0;
                }
                "Folder" => self.folder = value == "+",
                "Type" => self.folder = value == "Directory",
                // 7-Zip marks the folders of a .7z only here, after the size: `D drwxr-xr-x`.
                "Attributes" => {
                    let flags = value.split_whitespace().next().unwrap_or_default();
                    if flags.contains('D') {
                        self.sizes.remove(&self.name);
                    }
                }
                "Size" => {
                    self.size = value.trim().parse().unwrap_or(0);
                    if !self.folder {
                        self.sizes.insert(self.name.clone(), self.size);
                    }
                }
                "Comment" if line.contains(" = ") && !value.trim().is_empty() => {
                    self.comment = true
                }
                "Encrypted" => self.encrypted = value == "+",
                "Method" if value.starts_with("Copy") => self.stored(),
                _ => {}
            }
        }
    }

    fn stored(&mut self) {
        let smallest = self.sample.as_ref().is_none_or(|(s, _)| self.size < *s);
        if self.encrypted && !self.solid && (1..=SMALL).contains(&self.size) && smallest {
            self.sample = Some((self.size, self.name.clone()));
        }
    }

    fn contents(self) -> Contents {
        if self.comment {
            return Contents::default();
        }
        let sum = |sum: u64, size: &u64| sum.saturating_add(*size);
        let size = (!self.sizes.is_empty()).then(|| self.sizes.values().fold(0, sum));
        let files = (!self.sizes.is_empty()).then(|| {
            let mut files: Vec<ArchiveFile> = self
                .sizes
                .iter()
                .map(|(name, size)| ArchiveFile {
                    name: name.clone(),
                    size: *size,
                })
                .collect();
            files.sort_by(|a, b| a.name.cmp(&b.name));
            files
        });
        Contents {
            size,
            sample: self.sample.map(|(_, name)| name),
            files,
        }
    }
}

fn list_command(tool: &Tool, archive: &Path, pw: Option<&str>) -> Option<Command> {
    let mut cmd = new_command(tool);
    match tool.kind {
        Kind::SevenZip => {
            cmd.args(["l", "-slt"]);
            match pw {
                Some(pw) if !pw.is_empty() => cmd.arg(format!("-p{pw}")),
                _ => cmd.arg("-p"),
            };
        }
        // -v: with the files of the other volumes.
        Kind::Unrar => {
            cmd.args(["lt", "-v"]);
            match pw {
                Some(pw) if !pw.is_empty() => cmd.arg(format!("-p{pw}")),
                _ => cmd.arg("-p-"),
            };
        }
        Kind::Unar => return None,
    };
    cmd.arg(archive);
    Some(cmd)
}

/// Only what the first extractor for the archive can list.
pub(super) async fn contents(archive: &Path) -> Contents {
    read_contents(archive, None).await
}

/// The list with the password that opened the archive: a header-encrypted archive has no list
/// without it.
pub(super) async fn contents_with_password(archive: &Path, pw: &str) -> Contents {
    read_contents(archive, Some(pw)).await
}

async fn read_contents(archive: &Path, pw: Option<&str>) -> Contents {
    let list = async {
        let mut tools = available_tools().into_iter();
        let tool = tools.find(|t| t.kind != Kind::Unrar || is_rar(archive))?;
        let mut child = list_command(&tool, archive, pw)?
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let mut lines = BufReader::new(child.stdout.take()?).split(b'\n');
        let mut list = List::default();
        while let Some(line) = lines.next_segment().await.ok()? {
            list.line(&String::from_utf8_lossy(&line));
        }
        let listed = child.wait().await.ok()?.success();
        listed.then(|| list.contents())
    };
    let list = tokio::time::timeout(LIST_TIME, list).await;
    list.ok().flatten().unwrap_or_default()
}

impl Engine {
    /// An archive that does not fit is not begun; a smaller one after it may still fit.
    pub(super) async fn fits_into(&self, dir: &Path, contents: &Contents) -> Result<(), Failed> {
        let (Some(needed), Some(free)) = (contents.size, self.free_in(dir).await) else {
            return Ok(());
        };
        if needed <= free {
            return Ok(());
        }
        Err(Failed {
            message: crate::msg!(
                "server_extract_noRoom",
                path = dir.display(),
                needed = human(needed),
                free = human(free)
            ),
            wrong_password: false,
            ends_run: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Contents {
        let mut list = List::default();
        text.lines().for_each(|l| list.line(l));
        list.contents()
    }

    /// 7-Zip 23.01; p7zip 16.02 prints the same fields.
    #[test]
    fn list_of_7zip() {
        let text = "Listing archive: p.7z\n--\nPath = p.7z\nType = 7z\nPhysical Size = 200241\n\
                    Method = Copy 7zAES\nSolid = -\nBlocks = 2\n\n----------\nPath = film.bin\n\
                    Size = 200000000\nPacked Size = 200000000\nEncrypted = +\nMethod = Copy 7zAES:19\n\
                    Block = 0\n\nPath = sub\nFolder = +\nSize = 0\n\nPath = sub/small = 1.nfo\nSize = 3\nPacked Size = 16\nEncrypted = +\n\
                    Method = Copy 7zAES:19\nBlock = 1\n";
        let small = Some("sub/small = 1.nfo".to_string());
        let size = Some(200_000_003);
        let files = Some(vec![
            ArchiveFile {
                name: "film.bin".into(),
                size: 200_000_000,
            },
            ArchiveFile {
                name: "sub/small = 1.nfo".into(),
                size: 3,
            },
        ]);
        assert_eq!(
            read(text),
            Contents {
                size,
                sample: small,
                files: files.clone()
            }
        );
        // In a solid block it comes only after the large one; compressed data fails at once.
        for other in [
            text.replace("Solid = -", "Solid = +"),
            text.replace("Copy 7zAES", "LZMA2:24 7zAES"),
            text.replace("Encrypted = +", "Encrypted = -"),
        ] {
            assert_eq!(
                read(&other),
                Contents {
                    size,
                    sample: None,
                    files: files.clone()
                }
            );
        }
    }

    /// 7-Zip 23.01 on a ZIP: what a comment holds is not the list, also of a file in it.
    #[test]
    fn a_list_with_a_comment_is_not_believed() {
        let list = |archive: &str, file: &str| {
            read(&format!(
                "--\nPath = a.zip\nType = zip\n{archive}\n----------\nPath = film.txt\n\
                 Size = 5\nEncrypted = -\nComment = {file}\nMethod = Store\n"
            ))
        };
        assert_eq!(list("", "").size, Some(5));
        let several = "\n{\nRelease\n----------\nPath = x\nSize = 99\n}\n";
        assert_eq!(
            list(&format!("Comment = {several}"), ""),
            Contents::default()
        );
        assert_eq!(list("Comment = Release\n", ""), Contents::default());
        assert_eq!(list("", several), Contents::default());
        assert_eq!(list("", "Size = 99"), Contents::default());
    }

    #[test]
    fn sizes_past_any_disk_do_not_overflow() {
        let max = u64::MAX;
        let text = format!("----------\nPath = a\nSize = {max}\n\nPath = b\nSize = {max}\n");
        assert_eq!(read(&text).size, Some(max));
    }

    /// unrar 6.11 and 7.00: a file in two volumes, a comment in front.
    #[test]
    fn list_of_unrar() {
        let file = "        Name: film.bin\n        Type: File\n        Size: 200000\n Packed size: 99000\n";
        let text = format!(
            "UNRAR 7.00 freeware\n\nArchive: a.part1.rar\n\
             Details: RAR 5, volume\n\n{file}\nArchive: a.part2.rar\nDetails: RAR 5, volume\n\n{file}\n\
                     Name: small.nfo\n        Size: 3\n"
        );
        assert_eq!(read(&text).size, Some(200_003));
        let comment =
            "\nArchive comment:\nDetails: x\nName: x\nSize: 999999999999\n\nArchive: a.part";
        for volume in ["1", "2"] {
            let text = text.replace(
                &format!("\nArchive: a.part{volume}"),
                &format!("{comment}{volume}"),
            );
            assert_eq!(read(&text), Contents::default());
        }
        assert_eq!(read("Incorrect password for hp.rar\n"), Contents::default());
    }

    /// 7-Zip names a folder of a .7z only in its attributes, after the size.
    #[test]
    fn a_folder_of_a_7z_is_no_file() {
        let text = "----------\nPath = Film\nSize = 0\nPacked Size = 0\n\
                    Modified = 2026-12-26 07:00:00\nAttributes = D drwxr-xr-x\nCRC = \nEncrypted = -\n\
                    Method = \nBlock = \n\nPath = Film/film.mkv\nSize = 5\nPacked Size = 9\n\
                    Attributes = A -rw-r--r--\nEncrypted = -\nMethod = LZMA2:12\nBlock = 0\n\n\
                    Path = Film/D\nSize = 0\nPacked Size = 0\nAttributes = A -rw-r--r--\n";
        let files = read(text).files.unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Film/D", "Film/film.mkv"]);
    }

    /// unrar 7.00, `lt -v`, on an archive with `a = b.txt` (6 bytes) and `c.txt` (3 bytes).
    #[test]
    fn a_name_with_an_equals_sign_is_read_from_unrars_list() {
        let text = "Archive: eq.rar\nDetails: RAR 5\n\n        Name: c.txt\n        Type: File\n        Size: 3\n\n\
                    \x20       Name: a = b.txt\n        Type: File\n        Size: 6\n";
        let files = read(text).files.unwrap();
        let files: Vec<_> = files.iter().map(|f| (f.name.as_str(), f.size)).collect();
        assert_eq!(files, [("a = b.txt", 6), ("c.txt", 3)]);
    }
}
