//! Tags around the audio: ID3v2 (including Apple `iTunSMPB` gapless comments) at the start,
//! ID3v1 and APEv2 at the end (SPEC 6.1).

/// Parsed 10-byte ID3v2 header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id3v2Header {
    /// Major version: 2, 3, or 4.
    pub version: u8,
    /// Header flags byte.
    pub flags: u8,
    /// Body size in bytes (excludes the 10-byte header and optional 10-byte footer).
    pub body_len: u64,
    /// Footer size in bytes (`10` if flagged, else `0`).
    pub footer_len: u64,
}

impl Id3v2Header {
    /// Total tag length: 10-byte header + body + optional footer.
    pub fn total_len(&self) -> u64 {
        10 + self.body_len + self.footer_len
    }
}

/// Parses an ID3v2 header starting at `b[0]`; `None` when `b` does not start a valid tag.
#[optimize(size)]
pub fn id3v2_header(b: &[u8]) -> Option<Id3v2Header> {
    let h = b.get(..10)?;
    let version = *h.get(3)?;
    if h.get(..3)? != b"ID3" || !(2..=4).contains(&version) {
        return None;
    }
    let mut size: u64 = 0;
    for &s in h.get(6..10)? {
        if s >= 0x80 {
            return None;
        }
        size = size << 7 | u64::from(s);
    }
    let flags = *h.get(5)?;
    let footer_len = if flags & 0x10 != 0 { 10 } else { 0 };
    Some(Id3v2Header {
        version,
        flags,
        body_len: size,
        footer_len,
    })
}

/// Length of the ID3v2 tag starting at `b[0]` (header, body and footer if flagged); `None` when
/// `b` (at least 10 bytes) does not start one.
#[optimize(size)]
pub fn id3v2_len(b: &[u8]) -> Option<u64> {
    id3v2_header(b).map(|h| h.total_len())
}

/// Apple `iTunSMPB` gapless metadata from an ID3v2 `COMM`/`COM` frame.
///
/// The `delay` and `padding` fields exclude the 529-sample Layer III decoder delay: the total
/// start skip is `delay + 529`, and the exact output length is `length` samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItunSmpb {
    pub delay: u32,
    pub padding: u32,
    pub length: u64,
}

/// Decodes one ASCII hex digit.
fn hex_val(b: u8) -> Option<u64> {
    match b {
        b'0'..=b'9' => Some(u64::from(b - b'0')),
        b'a'..=b'f' => Some(u64::from(b - b'a' + 10)),
        b'A'..=b'F' => Some(u64::from(b - b'A' + 10)),
        _ => None,
    }
}

/// Parses space-separated hex values from an ASCII byte slice:
/// `<ignored> <delay:u32> <padding:u32> <length:u64> ...`
#[optimize(size)]
fn parse_itunsmpb_ascii(text: &[u8]) -> Option<ItunSmpb> {
    let mut i = 0usize;
    let mut fields = [0u64; 4];
    for slot in &mut fields {
        while let Some(&b) = text.get(i) {
            if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
                i += 1;
            } else {
                break;
            }
        }
        let mut val: u64 = 0;
        let mut digits = 0usize;
        while let Some(&b) = text.get(i) {
            let Some(d) = hex_val(b) else {
                break;
            };
            val = val.checked_shl(4)? | d;
            digits += 1;
            i += 1;
        }
        if digits == 0 {
            return None;
        }
        // Token must end at whitespace, NUL, or end-of-slice.
        if let Some(&b) = text.get(i)
            && !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0)
        {
            return None;
        }
        *slot = val;
    }
    let delay = u32::try_from(fields[1]).ok()?;
    let padding = u32::try_from(fields[2]).ok()?;
    let length = fields[3];
    if length == 0 {
        return None;
    }
    Some(ItunSmpb {
        delay,
        padding,
        length,
    })
}

/// Parses an ID3v2 `COMM` (v2.3/v2.4) or `COM` (v2.2) frame body for an `iTunSMPB` comment.
/// Supports ISO-8859-1 (`0`), UTF-16 with BOM (`1`), UTF-16BE (`2`), and UTF-8 (`3`).
#[optimize(size)]
pub fn parse_itunsmpb_comm(payload: &[u8]) -> Option<ItunSmpb> {
    let enc = *payload.first()?;
    // Byte 0 = encoding, bytes 1..4 = 3-byte language code.
    let rest = payload.get(4..)?;
    match enc {
        0 | 3 => {
            // NUL-terminated short content description: must equal "iTunSMPB".
            let desc = rest.get(..9)?;
            if desc != b"iTunSMPB\0" {
                return None;
            }
            parse_itunsmpb_ascii(rest.get(9..)?)
        }
        1 | 2 => {
            // UTF-16: optional BOM (enc == 1), then UTF-16 "iTunSMPB" + NUL (0x0000),
            // then optional second BOM, then UTF-16 ASCII hex text.
            let mut pos = 0usize;
            let mut le = false;
            if enc == 1 {
                let bom = rest.get(..2)?;
                if bom == [0xFF, 0xFE] {
                    le = true;
                    pos = 2;
                } else if bom == [0xFE, 0xFF] {
                    le = false;
                    pos = 2;
                } else {
                    return None;
                }
            }
            let read_u16 = |slice: &[u8], off: usize, little: bool| -> Option<u16> {
                let a = *slice.get(off)?;
                let b = *slice.get(off.checked_add(1)?)?;
                Some(if little {
                    u16::from_le_bytes([a, b])
                } else {
                    u16::from_be_bytes([a, b])
                })
            };
            for &want in b"iTunSMPB" {
                if read_u16(rest, pos, le)? != u16::from(want) {
                    return None;
                }
                pos += 2;
            }
            // Terminating UTF-16 NUL.
            if read_u16(rest, pos, le)? != 0 {
                return None;
            }
            pos += 2;
            // Some writers emit a second BOM before the comment text itself.
            let mut text_le = le;
            if enc == 1
                && let Some(bom) = rest.get(pos..pos + 2)
            {
                if bom == [0xFF, 0xFE] {
                    text_le = true;
                    pos += 2;
                } else if bom == [0xFE, 0xFF] {
                    text_le = false;
                    pos += 2;
                }
            }
            let mut ascii = [0u8; 128];
            let mut len = 0usize;
            while let Some(cu) = read_u16(rest, pos, text_le) {
                pos += 2;
                if cu == 0 {
                    break;
                }
                if cu > 0x7F {
                    return None;
                }
                let Some(slot) = ascii.get_mut(len) else {
                    break;
                };
                *slot = cu as u8;
                len += 1;
            }
            parse_itunsmpb_ascii(ascii.get(..len)?)
        }
        _ => None,
    }
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let w = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        *w.first()?,
        *w.get(1)?,
        *w.get(2)?,
        *w.get(3)?,
    ]))
}

/// Bytes at the end of the file taken by an APEv2 tag and/or an ID3v1 tag. `tail` is the last
/// min(file_len, 160) bytes. The result never exceeds `file_len`.
#[optimize(size)]
pub fn trailing_tags_len(tail: &[u8], file_len: u64) -> u64 {
    let mut end = tail.len();
    let mut total: u64 = 0;
    if end >= 128 && file_len >= 128 && tail.get(end - 128..end - 125) == Some(b"TAG") {
        total = 128;
        end -= 128;
    }
    if end >= 32
        && let Some(f) = tail.get(end - 32..end)
        && f.get(..8) == Some(b"APETAGEX")
    {
        let size = u64::from(le32(f, 12).unwrap_or(0));
        // A size below the footer's own 32 bytes is not a tag (plan 4, task 4).
        if size >= 32 {
            let flags = le32(f, 20).unwrap_or(0);
            let header = if flags & 0x8000_0000 != 0 { 32 } else { 0 };
            total = total.saturating_add(size).saturating_add(header);
        }
    }
    total.min(file_len)
}
