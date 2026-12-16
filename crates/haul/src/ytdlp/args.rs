//! yt-dlp's arguments for a download, and what it prints while it runs.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::NO_GENERIC;

/// Settings → Videos → Quality.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    #[default]
    Best,
    /// At most 1080p.
    Max1080,
    /// Only the sound, as m4a.
    Audio,
}

/// Settings → Videos → SponsorBlock: the segments its users marked (sponsor, self-promotion,
/// reminders to subscribe).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SponsorBlock {
    #[default]
    Off,
    /// As chapters in the file.
    Mark,
    /// Cut out.
    Remove,
}

pub struct Options {
    pub quality: Quality,
    pub sponsorblock: SponsorBlock,
    /// Without ffmpeg, picture and sound cannot be merged: only single-file formats then.
    pub ffmpeg: Option<PathBuf>,
    /// KiB/s, 0 = none.
    pub limit_kib: u32,
}

/// Before every progress line, so it cannot be mistaken for anything else yt-dlp prints.
const PROGRESS: &str = "HAUL-PROGRESS";
/// Before the finished file's path.
const FILE: &str = "HAUL-FILE";

/// Downloads `url` into `dir`; prints progress lines and the finished file's path.
pub fn download_args(o: &Options, dir: &Path, url: &str) -> Vec<String> {
    let mut a: Vec<String> = [
        "--no-config",
        "--newline",
        "--progress",
        "--no-playlist",
        "--no-warnings",
        "--no-mtime",
        "--continue",
        "--ies",
        NO_GENERIC,
        "--progress-template",
        // downloaded, total, estimated total; `NA` when unknown.
        "download:HAUL-PROGRESS %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s",
        "--print",
        "after_move:HAUL-FILE %(filepath)s",
        "-o",
        "%(title).150B [%(id)s].%(ext)s",
    ]
    .map(String::from)
    .to_vec();
    a.extend(["-P".into(), dir.display().to_string()]);
    match &o.ffmpeg {
        Some(ffmpeg) => {
            a.extend(["--ffmpeg-location".into(), ffmpeg.display().to_string()]);
            a.extend(with_ffmpeg(o.quality));
            a.extend(sponsorblock(o.sponsorblock));
        }
        // Single files only: the best one that has picture and sound together.
        None => a.extend(without_ffmpeg(o.quality)),
    }
    if o.limit_kib > 0 {
        a.extend(["--limit-rate".into(), format!("{}K", o.limit_kib)]);
    }
    a.extend(["--".into(), url.into()]);
    a
}

fn with_ffmpeg(q: Quality) -> Vec<String> {
    let args: &[&str] = match q {
        Quality::Best => &["--merge-output-format", "mp4/mkv"],
        Quality::Max1080 => &["-S", "res:1080", "--merge-output-format", "mp4/mkv"],
        Quality::Audio => &["-f", "ba/b", "-x", "--audio-format", "m4a"],
    };
    let mut a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    a.extend(["--embed-metadata", "--embed-chapters"].map(String::from));
    a
}

fn without_ffmpeg(q: Quality) -> Vec<String> {
    let args: &[&str] = match q {
        Quality::Best => &["-f", "b"],
        Quality::Max1080 => &["-f", "b", "-S", "res:1080"],
        Quality::Audio => &["-f", "ba[ext=m4a]/ba/b"],
    };
    args.iter().map(|s| s.to_string()).collect()
}

fn sponsorblock(s: SponsorBlock) -> Vec<String> {
    let args: &[&str] = match s {
        SponsorBlock::Off => &[],
        SponsorBlock::Mark => &["--sponsorblock-mark", "all"],
        SponsorBlock::Remove => &["--sponsorblock-remove", "sponsor,selfpromo,interaction"],
    };
    args.iter().map(|s| s.to_string()).collect()
}

/// A line yt-dlp printed during a download.
#[derive(Debug, PartialEq)]
pub enum Line {
    /// Bytes of the current file, and its total or estimate.
    Progress(u64, Option<u64>),
    /// The finished file.
    File(PathBuf),
    Other,
}

pub fn parse_line(line: &str) -> Line {
    if let Some(rest) = line.strip_prefix(FILE) {
        return Line::File(PathBuf::from(rest.trim()));
    }
    let Some(rest) = line.strip_prefix(PROGRESS) else {
        return Line::Other;
    };
    let num = |s: Option<&str>| s.and_then(|v| v.parse::<f64>().ok()).map(|v| v as u64);
    let mut parts = rest.split_whitespace();
    let (done, total, estimate) = (parts.next(), parts.next(), parts.next());
    match num(done) {
        Some(done) => Line::Progress(done, num(total).or(num(estimate))),
        None => Line::Other,
    }
}

/// Bytes over all files of a download: video and sound come one after the other, each counting
/// from zero.
#[derive(Debug, Default)]
pub struct Tally {
    /// The files before the current one.
    before: u64,
    current: u64,
    current_total: Option<u64>,
}

impl Tally {
    /// Counts a progress line; returns bytes done and the known total.
    pub fn add(&mut self, done: u64, total: Option<u64>) -> (u64, Option<u64>) {
        if done < self.current {
            // The next file started.
            self.before += self.current_total.unwrap_or(self.current).max(self.current);
        }
        self.current = done;
        self.current_total = total;
        (self.before + done, total.map(|t| self.before + t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(quality: Quality, sponsorblock: SponsorBlock, ffmpeg: bool) -> String {
        let o = Options {
            quality,
            sponsorblock,
            ffmpeg: ffmpeg.then(|| PathBuf::from("/usr/bin/ffmpeg")),
            limit_kib: 0,
        };
        download_args(&o, Path::new("/tmp/7.video"), "https://v.example/x").join(" ")
    }

    #[test]
    fn quality_and_sponsorblock() {
        let best = args(Quality::Best, SponsorBlock::Off, true);
        assert!(best.contains("--merge-output-format mp4/mkv --embed-metadata"));
        assert!(!best.contains(" -f ") && !best.contains("sponsorblock"));
        assert!(best.contains("-P /tmp/7.video") && best.ends_with("-- https://v.example/x"));
        assert!(args(Quality::Max1080, SponsorBlock::Mark, true)
            .contains("-S res:1080 --merge-output-format mp4/mkv --embed-metadata --embed-chapters --sponsorblock-mark all"));
        assert!(
            args(Quality::Audio, SponsorBlock::Off, true).contains("-f ba/b -x --audio-format m4a")
        );
        // Without ffmpeg: single files, and nothing that needs it.
        let plain = args(Quality::Best, SponsorBlock::Remove, false);
        assert!(
            plain.contains("-f b") && !plain.contains("sponsorblock") && !plain.contains("--embed")
        );
        assert!(args(Quality::Max1080, SponsorBlock::Off, false).contains("-f b -S res:1080"));
    }

    #[test]
    fn progress_and_file_lines() {
        assert_eq!(
            parse_line("HAUL-PROGRESS 1024 4096 NA"),
            Line::Progress(1024, Some(4096))
        );
        assert_eq!(
            parse_line("HAUL-PROGRESS 10 NA 2048.5"),
            Line::Progress(10, Some(2048))
        );
        assert_eq!(parse_line("HAUL-PROGRESS NA NA NA"), Line::Other);
        assert_eq!(
            parse_line("HAUL-FILE /tmp/7.video/A b [x].mp4"),
            Line::File(PathBuf::from("/tmp/7.video/A b [x].mp4"))
        );
        assert_eq!(parse_line("[youtube] x: Downloading webpage"), Line::Other);
    }

    #[test]
    fn picture_then_sound_add_up() {
        let mut t = Tally::default();
        assert_eq!(t.add(500, Some(1000)), (500, Some(1000)));
        assert_eq!(t.add(1000, Some(1000)), (1000, Some(1000)));
        // The sound starts from zero.
        assert_eq!(t.add(100, Some(300)), (1100, Some(1300)));
        assert_eq!(t.add(300, Some(300)), (1300, Some(1300)));
    }
}
