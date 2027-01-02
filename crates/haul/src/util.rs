use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Turns an arbitrary string into something safe to use as a single path component.
pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "download".to_string()
    } else {
        trimmed.chars().take(240).collect()
    }
}

/// Sanitizes a relative directory like `Filme/2025`, keeping the separators but dropping
/// anything that could escape the base directory.
pub fn sanitize_rel_dir(dir: &str) -> String {
    dir.split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != "." && *p != "..")
        .map(sanitize_filename)
        .collect::<Vec<_>>()
        .join("/")
}

/// Best-effort file name from a URL's last path segment.
pub fn filename_from_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let segments: Vec<String> = parsed
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .to_string()
        })
        .collect();
    let last = segments.last()?;
    // `/file/<id>/Name.rar/file` (Mediafire) and the like: the name is the segment before.
    let named = |s: &&String| {
        s.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty()
                && (2..=5).contains(&ext.len())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
    };
    let pick = if named(&last) {
        last
    } else {
        segments.iter().rev().find(named).unwrap_or(last)
    };
    Some(sanitize_filename(pick))
}

/// Parses `Content-Disposition` for `filename*=` (RFC 5987) or `filename=`.
pub fn filename_from_disposition(value: &str) -> Option<String> {
    let mut plain = None;
    for part in value.split(';').map(str::trim) {
        let (k, v) = match part.split_once('=') {
            Some(kv) => kv,
            None => continue,
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim();
        if k == "filename*" {
            let raw = v.splitn(3, '\'').nth(2).unwrap_or(v);
            let decoded = percent_encoding::percent_decode_str(raw.trim_matches('"'))
                .decode_utf8_lossy()
                .to_string();
            return Some(sanitize_filename(&decoded));
        }
        if k == "filename" {
            plain = Some(sanitize_filename(v.trim_matches('"')));
        }
    }
    plain
}

/// Whether two addresses lead to the same server: a saved password or key goes only there, or
/// changing the address would hand it to somebody else.
pub fn same_server(a: &str, b: &str) -> bool {
    // Not `Url::origin`: that of a `socks5://` address equals no other, not even its own.
    let server = |address: &str| {
        let url = url::Url::parse(address).ok()?;
        let host = url.host_str()?.to_string();
        Some((url.scheme().to_string(), host, url.port_or_known_default()))
    };
    server(a) == server(b)
}

/// An address without login and query, which can hold a password or key.
pub fn page_of(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(url) if url.origin().is_tuple() => url.origin().ascii_serialization() + url.path(),
        _ => "…".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_without_their_secrets() {
        let url = "https://me:pw@x.org:8443/a/b?key=S3cret#frag";
        assert_eq!(page_of(url), "https://x.org:8443/a/b");
        assert_eq!(page_of("no address"), "…");
    }

    #[test]
    fn same_servers() {
        assert!(same_server("http://x.org", "http://x.org:80/a"));
        assert!(same_server("socks5://vpn:1080", "socks5://vpn:1080/"));
        for other in ["socks5://evil:1080", "socks5://vpn:1", "http://vpn:1080"] {
            assert!(!same_server("socks5://vpn:1080", other), "{other}");
        }
    }

    #[test]
    fn filenames() {
        assert_eq!(sanitize_filename("../a/b?.rar"), "_a_b_.rar");
        assert_eq!(sanitize_rel_dir("../Filme//2025/./x"), "Filme/2025/x");
        assert_eq!(
            filename_from_url("https://x.org/a/Some%20File.iso?x=1").unwrap(),
            "Some File.iso"
        );
        assert_eq!(
            filename_from_url("https://www.mediafire.com/file/q1w2/Film.part1.rar/file").unwrap(),
            "Film.part1.rar"
        );
        assert_eq!(
            filename_from_url("https://ddownload.com/abcdefghijkl").unwrap(),
            "abcdefghijkl"
        );
        assert_eq!(
            filename_from_url("https://x.org/v1.2/download").unwrap(),
            "download"
        );
        assert_eq!(
            filename_from_disposition("attachment; filename=\"a b.zip\"").unwrap(),
            "a b.zip"
        );
        assert_eq!(
            filename_from_disposition("attachment; filename=x; filename*=UTF-8''%C3%A4.zip")
                .unwrap(),
            "ä.zip"
        );
    }
}
