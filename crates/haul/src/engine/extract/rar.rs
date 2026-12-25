//! What a RAR file says about the volumes behind it.

use std::path::Path;

/// A RAR variable-length integer (RAR5 "vint") at `b[at..]`: its value and length.
fn vint(b: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (i, byte) in b.get(at..)?.iter().take(10).enumerate() {
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

/// Whether the RAR file says another volume follows: its end-of-archive block, the last block of
/// every volume, has the flag "not last volume" (RAR5: end of archive flag 0x0001; RAR 2.9–4:
/// ENDARC_HEAD flag 0x0001, "archive continues in next volume"; rarlab technote). Some bytes
/// may follow the block (a RAR5 part01 of 2026-09-30 has 7 more, 7-Zip's "Tail Size = 7"), so
/// it is searched in the file's last bytes: the one nearest the end with a matching checksum.
/// `None` when it is no RAR or no such block is there, so nothing is assumed then.
pub(super) fn rar_continues(path: &Path) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut sig = [0u8; 8];
    f.read_exact(&mut sig).ok()?;
    let rar5 = sig == *b"Rar!\x1a\x07\x01\x00";
    if !rar5 && sig[..7] != *b"Rar!\x1a\x07\x00" {
        return None;
    }
    let len = f.metadata().ok()?.len();
    let n = len.min(64);
    f.seek(SeekFrom::Start(len - n)).ok()?;
    let mut tail = vec![0u8; n as usize];
    f.read_exact(&mut tail).ok()?;
    let end = tail.len();
    if rar5 {
        // CRC32 (4 bytes), header size (vint), then type 5, header flags, end of archive flags;
        // the CRC covers the header from its size field to its end.
        for p in (0..end.saturating_sub(7)).rev() {
            let Some((size, size_len)) = vint(&tail, p + 4) else {
                continue;
            };
            let body = p + 4 + size_len;
            let Some(head_end) = usize::try_from(size).ok().and_then(|s| body.checked_add(s))
            else {
                continue;
            };
            if size < 3 || head_end > end {
                continue;
            }
            let crc = u32::from_le_bytes(tail[p..p + 4].try_into().ok()?);
            if crc32fast::hash(&tail[p + 4..head_end]) != crc {
                continue;
            }
            let Some((5, l1)) = vint(&tail, body) else {
                continue;
            };
            let (flags, l2) = vint(&tail, body + l1)?;
            let mut at = body + l1 + l2;
            if flags & 0x0001 != 0 {
                at += vint(&tail, at)?.1; // extra area size
            }
            if flags & 0x0002 != 0 {
                at += vint(&tail, at)?.1; // data size
            }
            if at >= head_end {
                return None;
            }
            return Some(vint(&tail, at)?.0 & 0x0001 != 0);
        }
        None
    } else {
        // HEAD_CRC (2), HEAD_TYPE 0x7b, HEAD_FLAGS (2), HEAD_SIZE (2, 7 to 13 with the optional
        // fields); the CRC is the low half of the CRC32 of the header from HEAD_TYPE on.
        for p in (0..end.saturating_sub(6)).rev() {
            if tail[p + 2] != 0x7b {
                continue;
            }
            let size = u16::from_le_bytes([tail[p + 5], tail[p + 6]]) as usize;
            if !(7..=13).contains(&size) || p + size > end {
                continue;
            }
            let crc = u16::from_le_bytes([tail[p], tail[p + 1]]);
            if crc32fast::hash(&tail[p + 2..p + size]) as u16 != crc {
                continue;
            }
            return Some(u16::from_le_bytes([tail[p + 3], tail[p + 4]]) & 0x0001 != 0);
        }
        None
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A RAR5 volume as far as the check reads it: signature, some data, end of archive block
    /// (rarlab technote: CRC32, size 3, type 5, flags 0, end of archive flags).
    pub(in crate::engine::extract) fn rar5(continues: bool) -> Vec<u8> {
        let mut b = b"Rar!\x1a\x07\x01\x00".to_vec();
        b.extend([0u8; 40]);
        let body = [0x03, 0x05, 0x00, u8::from(continues)];
        b.extend(crc32fast::hash(&body).to_le_bytes());
        b.extend(body);
        b
    }

    /// A RAR 2.9–4 volume: signature, data, ENDARC_HEAD (type 0x7b), with the volume number
    /// field (flag 0x0008) when `vol` is given.
    pub(in crate::engine::extract) fn rar4(continues: bool, vol: Option<u16>) -> Vec<u8> {
        let mut b = b"Rar!\x1a\x07\x00".to_vec();
        b.extend([0u8; 40]);
        let flags: u16 = u16::from(continues) | if vol.is_some() { 0x0008 } else { 0 };
        let size: u16 = 7 + if vol.is_some() { 2 } else { 0 };
        let mut head = vec![0x7b];
        head.extend(flags.to_le_bytes());
        head.extend(size.to_le_bytes());
        if let Some(v) = vol {
            head.extend(v.to_le_bytes());
        }
        b.extend((crc32fast::hash(&head) as u16).to_le_bytes());
        b.extend(head);
        b
    }

    #[test]
    fn rar_end_block_says_whether_a_volume_follows() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: Vec<u8>| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        assert_eq!(rar_continues(&at("a", rar5(true))), Some(true));
        assert_eq!(rar_continues(&at("b", rar5(false))), Some(false));
        assert_eq!(rar_continues(&at("c", rar4(true, None))), Some(true));
        assert_eq!(rar_continues(&at("d", rar4(false, Some(3)))), Some(false));
        assert_eq!(rar_continues(&at("e", rar4(true, Some(0)))), Some(true));
        // The end of a real part01 (2026-09-30): the block, then 7 more bytes.
        let mut real = b"Rar!\x1a\x07\x01\x00".to_vec();
        real.extend([
            0x3b, 0x85, 0xa8, 0xa0, 0x98, 0x7c, 0x0a, 0x03, 0x02, 0x80, 0xea, 0xf9, 0xc7, 0xf8,
            0x4b, 0xdd, 0x01, 0x8b, 0x47, 0x51, 0x26, 0x03, 0x05, 0x04, 0x01, 0x00, 0x00, 0x00,
            0x00, 0xd9, 0xac, 0xb5,
        ]);
        assert_eq!(rar_continues(&at("real", real.clone())), Some(true));
        // The same as the last volume: flag 0, with its checksum.
        let n = real.len();
        real[n - 8] = 0x00;
        let crc = crc32fast::hash(&real[n - 11..n - 7]).to_le_bytes();
        real[n - 15..n - 11].copy_from_slice(&crc);
        assert_eq!(rar_continues(&at("real-last", real)), Some(false));
        let mut r4 = rar4(true, None);
        r4.extend([0u8; 5]);
        assert_eq!(rar_continues(&at("r4-tail", r4)), Some(true));
        // A wrong checksum, no end block or no RAR at all: nothing is assumed.
        let mut bad = rar5(true);
        let n = bad.len();
        bad[n - 5] ^= 0xff;
        assert_eq!(rar_continues(&at("f", bad)), None);
        assert_eq!(
            rar_continues(&at("g", b"Rar!\x1a\x07\x01\x00 data".to_vec())),
            None
        );
        assert_eq!(rar_continues(&at("h", b"PK\x03\x04 zip".to_vec())), None);
        assert_eq!(rar_continues(&at("i", Vec::new())), None);
    }
}
