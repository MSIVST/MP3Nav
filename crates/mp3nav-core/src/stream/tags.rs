//! Tags around the audio: ID3v2 at the start, ID3v1 and APEv2 at the end (SPEC 6.1).

/// Length of the ID3v2 tag starting at `b[0]` (header, body and footer if flagged); `None` when
/// `b` (at least 10 bytes) does not start one.
pub fn id3v2_len(b: &[u8]) -> Option<u64> {
    let h = b.get(..10)?;
    if h.get(..3)? != b"ID3" || !(2..=4).contains(h.get(3)?) {
        return None;
    }
    let mut size: u64 = 0;
    for &s in h.get(6..10)? {
        if s >= 0x80 {
            return None;
        }
        size = size << 7 | u64::from(s);
    }
    let footer = if h.get(5)? & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let w = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([*w.first()?, *w.get(1)?, *w.get(2)?, *w.get(3)?]))
}

/// Bytes at the end of the file taken by an APEv2 tag and/or an ID3v1 tag. `tail` is the last
/// min(file_len, 160) bytes. The result never exceeds `file_len`.
pub fn trailing_tags_len(tail: &[u8], file_len: u64) -> u64 {
    let mut end = tail.len();
    let mut total: u64 = 0;
    if end >= 128 && file_len >= 128 && tail.get(end - 128..end - 125) == Some(b"TAG") {
        total = 128;
        end -= 128;
    }
    if end >= 32 {
        if let Some(f) = tail.get(end - 32..end) {
            if f.get(..8) == Some(b"APETAGEX") {
                let size = u64::from(le32(f, 12).unwrap_or(0));
                // A size below the footer's own 32 bytes is not a tag (plan 4, task 4).
                if size >= 32 {
                    let flags = le32(f, 20).unwrap_or(0);
                    let header = if flags & 0x8000_0000 != 0 { 32 } else { 0 };
                    total = total.saturating_add(size).saturating_add(header);
                }
            }
        }
    }
    total.min(file_len)
}
