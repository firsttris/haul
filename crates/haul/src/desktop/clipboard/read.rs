//! Reading one copy from the program that holds it, through a pipe: with a deadline, so a
//! program that never writes cannot stall the watcher, and up to a size, so a huge copy is
//! dropped unread.

use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use super::links::MAX_TEXT;

/// How long the program holding the clipboard gets to hand its text over.
const DEADLINE: Duration = Duration::from_secs(2);

/// MIME types of text, best first.
pub const TEXT_TYPES: [&str; 4] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
];

/// Set by password managers (KeePassXC, KDE) next to a copied password: such a copy is not
/// even read.
pub const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// The text type to ask for among `offered`, unless the copy is marked as a secret or holds no
/// text.
pub fn pick_type(offered: &[String]) -> Option<&str> {
    if offered.iter().any(|t| t == SECRET_HINT) {
        return None;
    }
    TEXT_TYPES
        .iter()
        .find_map(|want| offered.iter().find(|t| t.as_str() == *want))
        .map(String::as_str)
}

/// The whole text from `pipe` until the writer closes it; `None` when it takes too long, is too
/// big or is no UTF-8.
pub fn from_pipe(mut pipe: io::PipeReader) -> Option<String> {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let left = DEADLINE.checked_sub(start.elapsed())?;
        let mut fds = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // Rounded up: poll waits whole milliseconds, and rounded down it returns before the
        // deadline. The deadline above decides when to give up, not poll's timeout.
        let ms = i32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(i32::MAX);
        // SAFETY: one valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&raw mut fds, 1, ms) };
        if ready == 0 {
            continue;
        }
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return None;
        }
        match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_TEXT {
                    return None;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn picks_utf8_text_and_skips_secrets() {
        let offered = |ts: &[&str]| ts.iter().map(|t| (*t).to_string()).collect::<Vec<_>>();
        assert_eq!(
            pick_type(&offered(&[
                "text/html",
                "text/plain",
                "text/plain;charset=utf-8"
            ])),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(pick_type(&offered(&["TARGETS", "STRING"])), Some("STRING"));
        assert_eq!(pick_type(&offered(&["image/png"])), None);
        assert_eq!(pick_type(&offered(&["text/plain", SECRET_HINT])), None);
    }

    #[test]
    fn reads_until_closed_and_gives_up_on_a_silent_writer() {
        let (r, mut w) = io::pipe().unwrap();
        w.write_all("https://example.org/a".as_bytes()).unwrap();
        drop(w);
        assert_eq!(from_pipe(r).as_deref(), Some("https://example.org/a"));

        let (r, w) = io::pipe().unwrap();
        let start = Instant::now();
        assert_eq!(from_pipe(r), None);
        assert!(start.elapsed() >= DEADLINE);
        drop(w);
    }
}
