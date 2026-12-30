use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use mp3nav_core::header::{Header, Layer, Mode, Version, compatible, find_frame, parse_header};
use mp3nav_core::stream::tags::{id3v2_len, trailing_tags_len};
use mp3nav_core::stream::xing;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Id3Tags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub track: Option<String>,
    pub tag_version: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TrackMeta {
    pub filename: String,
    pub file_size: u64,
    pub tags: Id3Tags,
    pub version: &'static str,
    pub layer: &'static str,
    pub mode: &'static str,
    pub sample_rate: u32,
    pub channels: u8,
    pub bitrate_kbps: u32,
    pub is_vbr: bool,
    pub encoder: Option<String>,
    pub duration_samples: Option<u64>,
    pub duration_exact: bool,
}

impl TrackMeta {
    pub fn display_title(&self) -> &str {
        self.tags
            .title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.filename)
    }
}

/// Sanitize untrusted tag text so control bytes, ANSI escapes, BOMs, and zero-width / BiDi
/// formatting characters never corrupt terminal layout or trigger escape sequences.
pub fn sanitize_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        let u = ch as u32;
        if ch == '\0'
            || u == 0xFEFF
            || u == 0x00AD
            || matches!(
                u,
                0x200B..=0x200F
                    | 0x202A..=0x202E
                    | 0x2060..=0x206F
                    | 0xFE00..=0xFE0F
                    | 0xE0100..=0xE01EF
            )
        {
            continue;
        }
        if ch.is_control()
            || matches!(u, 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000)
        {
            let is_ws = ch == '\t'
                || ch == '\r'
                || ch == '\n'
                || matches!(u, 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000);
            if is_ws && !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch == ' ' {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        out.push(ch);
    }
    out.trim().to_string()
}

fn read_exact_or_eof(file: &mut File, buf: &mut [u8]) -> usize {
    let mut got = 0;
    while got < buf.len() {
        match file.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    got
}

fn decode_synchsafe(b: [u8; 4]) -> Option<u32> {
    if b.iter().any(|&x| x >= 0x80) {
        return None;
    }
    Some(
        (u32::from(b[0]) << 21)
            | (u32::from(b[1]) << 14)
            | (u32::from(b[2]) << 7)
            | u32::from(b[3]),
    )
}

fn undo_unsync(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        out.push(data[i]);
        if data[i] == 0xFF && i + 1 < data.len() && data[i + 1] == 0x00 {
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

/// Windows-1252 mapping for bytes `0x80..=0x9F` (undefined slots map to `'\0'` and get stripped).
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\0', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\0', '\u{017D}', '\0',
    '\0', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\0', '\u{017E}', '\u{0178}',
];

/// Decode a single segment tagged as ISO-8859-1 (or ID3v1):
/// - If non-ASCII bytes form valid UTF-8 without C1 controls (a very common tagger quirk),
///   decode as UTF-8 to avoid `CafÃ©` mojibake.
/// - Otherwise decode as Windows-1252 so smart quotes/dashes (`0x80..=0x9F`) survive instead
///   of being dropped as Unicode C1 control characters.
fn decode_cp1252_or_utf8_segment(seg: &[u8]) -> String {
    if seg.iter().any(|&b| b >= 0x80)
        && let Ok(s) = std::str::from_utf8(seg)
        && !s.chars().any(|c| matches!(c as u32, 0x80..=0x9F))
    {
        return s.strip_prefix('\u{FEFF}').unwrap_or(s).to_string();
    }
    let mut out = String::with_capacity(seg.len());
    for &b in seg {
        let ch = if (0x80..=0x9F).contains(&b) {
            CP1252_HIGH[(b - 0x80) as usize]
        } else {
            b as char
        };
        if ch != '\0' {
            out.push(ch);
        }
    }
    out
}

fn decode_latin1(bytes: &[u8]) -> String {
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let end = trimmed
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |i| i + 1);
    let active = &trimmed[..end];
    if active.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    for seg in active.split(|&b| b == 0) {
        if seg.is_empty() {
            continue;
        }
        let s = sanitize_text(&decode_cp1252_or_utf8_segment(seg));
        if !s.is_empty() {
            parts.push(s);
        }
    }
    parts.join(", ")
}

fn detect_utf16_be(bytes: &[u8], default_be: bool) -> (bool, &[u8]) {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        return (true, &bytes[2..]);
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        return (false, &bytes[2..]);
    }
    // Heuristic for BOM-less UTF-16 frames: ASCII characters have 0x00 in the high byte.
    let pairs = bytes.as_chunks::<2>().0;
    if !pairs.is_empty() {
        let even_zeros = pairs.iter().filter(|&&[a, b]| a == 0 && b != 0).count();
        let odd_zeros = pairs.iter().filter(|&&[a, b]| a != 0 && b == 0).count();
        if even_zeros > odd_zeros {
            return (true, bytes);
        }
        if odd_zeros > even_zeros {
            return (false, bytes);
        }
    }
    (default_be, bytes)
}

fn decode_utf16(bytes: &[u8], default_be: bool) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let (mut be, slice) = detect_utf16_be(bytes, default_be);
    let mut parts = Vec::new();
    let mut units = Vec::with_capacity(slice.len() / 2);

    let flush = |units: &mut Vec<u16>, parts: &mut Vec<String>| {
        if !units.is_empty() {
            let s = sanitize_text(&String::from_utf16_lossy(units));
            if !s.is_empty() {
                parts.push(s);
            }
            units.clear();
        }
    };

    for &[b0, b1] in slice.as_chunks::<2>().0 {
        let u = if be {
            u16::from_be_bytes([b0, b1])
        } else {
            u16::from_le_bytes([b0, b1])
        };
        if u == 0 {
            flush(&mut units, &mut parts);
            continue;
        }
        // Handle embedded BOMs in ID3v2.4 multi-value UTF-16 frames.
        if units.is_empty() && u == 0xFEFF {
            continue;
        }
        if units.is_empty() && u == 0xFFFE {
            be = !be;
            continue;
        }
        units.push(u);
    }
    flush(&mut units, &mut parts);
    parts.join(", ")
}

fn decode_utf8(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |i| i + 1);
    let active = &bytes[..end];
    if active.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    for seg in active.split(|&b| b == 0) {
        if seg.is_empty() {
            continue;
        }
        let lossy = String::from_utf8_lossy(seg);
        let stripped = lossy.strip_prefix('\u{FEFF}').unwrap_or(&lossy);
        let s = sanitize_text(stripped);
        if !s.is_empty() {
            parts.push(s);
        }
    }
    parts.join(", ")
}

fn decode_id3_text_frame(payload: &[u8]) -> Option<String> {
    let (&enc, rest) = payload.split_first()?;
    let raw = match enc {
        0 => decode_latin1(rest),
        1 => decode_utf16(rest, false),
        2 => decode_utf16(rest, true),
        3 => decode_utf8(rest),
        _ => decode_latin1(rest),
    };
    let clean = sanitize_text(&raw);
    if clean.is_empty() { None } else { Some(clean) }
}

fn assign_frame(tags: &mut Id3Tags, id: &[u8], payload: &[u8]) {
    let val = match decode_id3_text_frame(payload) {
        Some(v) => v,
        None => return,
    };
    match id {
        b"TIT2" | b"TT2" if tags.title.is_none() => tags.title = Some(val),
        b"TPE1" | b"TP1" if tags.artist.is_none() => tags.artist = Some(val),
        b"TALB" | b"TAL" if tags.album.is_none() => tags.album = Some(val),
        b"TDRC" | b"TYER" | b"TYE" if tags.year.is_none() => {
            // Keep YYYY if TDRC is an ISO timestamp like 2024-05-12T...
            let year = if val.len() >= 4 && val.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
                val[..4].to_string()
            } else {
                val
            };
            tags.year = Some(year);
        }
        b"TRCK" | b"TRK" if tags.track.is_none() => tags.track = Some(val),
        _ => {}
    }
}

fn is_wanted_id(id: &[u8]) -> bool {
    matches!(
        id,
        b"TIT2" | b"TPE1" | b"TALB" | b"TDRC" | b"TYER" | b"TRCK"
            | b"TT2" | b"TP1" | b"TAL" | b"TYE" | b"TRK"
    )
}

fn parse_id3v2_frames_slice(major: u8, data: &[u8], tags: &mut Id3Tags) {
    let mut pos = 0usize;
    let hdr_len = if major == 2 { 6 } else { 10 };
    while pos + hdr_len <= data.len() {
        if data[pos] == 0 {
            break;
        }
        let (id, fsize, flags1) = if major == 2 {
            let id = &data[pos..pos + 3];
            let sz = (usize::from(data[pos + 3]) << 16)
                | (usize::from(data[pos + 4]) << 8)
                | usize::from(data[pos + 5]);
            (id, sz, 0u8)
        } else {
            let id = &data[pos..pos + 4];
            let raw = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
            let sz = if major == 4 {
                decode_synchsafe(raw).unwrap_or_else(|| u32::from_be_bytes(raw)) as usize
            } else {
                u32::from_be_bytes(raw) as usize
            };
            (id, sz, data[pos + 9])
        };
        pos += hdr_len;
        if fsize == 0 || fsize > data.len().saturating_sub(pos) {
            break;
        }
        if is_wanted_id(id) && fsize <= 64 * 1024 {
            let mut slice = &data[pos..pos + fsize];
            if major == 4 && (flags1 & 0x01) != 0 && slice.len() >= 4 {
                slice = &slice[4..];
            }
            if major == 4 && (flags1 & 0x02) != 0 {
                let decoded = undo_unsync(slice);
                assign_frame(tags, id, &decoded);
            } else {
                assign_frame(tags, id, slice);
            }
        }
        pos += fsize;
    }
}

/// Parse one ID3v2 tag starting at `offset` in `file`, returning the offset after the tag.
fn parse_one_id3v2(file: &mut File, offset: u64, file_len: u64, tags: &mut Id3Tags) -> Option<u64> {
    if offset.saturating_add(10) > file_len {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut hdr = [0u8; 10];
    if read_exact_or_eof(file, &mut hdr) < 10 {
        return None;
    }
    let total_len = id3v2_len(&hdr)?;
    let major = hdr[3];
    let flags = hdr[5];
    let body_size = decode_synchsafe([hdr[6], hdr[7], hdr[8], hdr[9]])? as u64;
    let body_start = offset + 10;
    let body_end = body_start.saturating_add(body_size).min(file_len);
    let next_off = offset.saturating_add(total_len).min(file_len);

    if tags.tag_version.is_none() {
        tags.tag_version = Some(format!("ID3v2.{major}"));
    }

    // Tag-level unsynchronisation on v2.2 / v2.3: read up to 2 MiB and de-unsync in memory.
    let tag_unsync = (flags & 0x80) != 0 && major < 4;
    if tag_unsync {
        if body_size <= 2 * 1024 * 1024 {
            let mut raw = vec![0u8; (body_end - body_start) as usize];
            let got = read_exact_or_eof(file, &mut raw);
            raw.truncate(got);
            let decoded = undo_unsync(&raw);
            let mut start = 0usize;
            if (flags & 0x40) != 0 && major == 3 && decoded.len() >= 4 {
                let ext = u32::from_be_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]) as usize;
                start = (4usize.saturating_add(ext)).min(decoded.len());
            }
            parse_id3v2_frames_slice(major, &decoded[start..], tags);
        }
        return Some(next_off);
    }

    // Stream frame headers directly from the file so multi-MB APIC cover art is skipped via seek.
    let mut cur = body_start;
    if (flags & 0x40) != 0 && cur + 4 <= body_end {
        let mut ext_hdr = [0u8; 4];
        if read_exact_or_eof(file, &mut ext_hdr) == 4 {
            if major == 4 {
                let ext = decode_synchsafe(ext_hdr).unwrap_or(0) as u64;
                if ext >= 6 {
                    cur = cur.saturating_add(ext).min(body_end);
                }
            } else if major == 3 {
                let ext = u32::from_be_bytes(ext_hdr) as u64;
                cur = cur.saturating_add(4 + ext).min(body_end);
            }
            let _ = file.seek(SeekFrom::Start(cur));
        }
    }

    let hdr_len: u64 = if major == 2 { 6 } else { 10 };
    let mut fhdr = [0u8; 10];
    while cur + hdr_len <= body_end {
        if file.seek(SeekFrom::Start(cur)).is_err() {
            break;
        }
        if read_exact_or_eof(file, &mut fhdr[..hdr_len as usize]) < hdr_len as usize {
            break;
        }
        if fhdr[0] == 0 {
            break;
        }
        let (id, fsize, flags1): (&[u8], u64, u8) = if major == 2 {
            let sz = (u64::from(fhdr[3]) << 16) | (u64::from(fhdr[4]) << 8) | u64::from(fhdr[5]);
            (&fhdr[0..3], sz, 0)
        } else {
            let raw = [fhdr[4], fhdr[5], fhdr[6], fhdr[7]];
            let sz = if major == 4 {
                decode_synchsafe(raw).unwrap_or_else(|| u32::from_be_bytes(raw)) as u64
            } else {
                u32::from_be_bytes(raw) as u64
            };
            (&fhdr[0..4], sz, fhdr[9])
        };
        cur += hdr_len;
        if fsize == 0 || cur + fsize > body_end {
            break;
        }
        if is_wanted_id(id) && fsize <= 64 * 1024 {
            let mut payload = vec![0u8; fsize as usize];
            let got = read_exact_or_eof(file, &mut payload);
            payload.truncate(got);
            let mut slice = payload.as_slice();
            if major == 4 && (flags1 & 0x01) != 0 && slice.len() >= 4 {
                slice = &slice[4..];
            }
            if major == 4 && (flags1 & 0x02) != 0 {
                let decoded = undo_unsync(slice);
                assign_frame(tags, id, &decoded);
            } else {
                assign_frame(tags, id, slice);
            }
        }
        cur += fsize;
    }

    Some(next_off)
}

fn parse_id3v1(file: &mut File, file_len: u64, tags: &mut Id3Tags) {
    if file_len < 128 {
        return;
    }
    if file.seek(SeekFrom::Start(file_len - 128)).is_err() {
        return;
    }
    let mut buf = [0u8; 128];
    if read_exact_or_eof(file, &mut buf) < 128 || &buf[..3] != b"TAG" {
        return;
    }
    if tags.tag_version.is_none() {
        tags.tag_version = Some("ID3v1".to_string());
    }
    let clean = |s: &[u8]| {
        let t = sanitize_text(&decode_latin1(s));
        if t.is_empty() { None } else { Some(t) }
    };
    if tags.title.is_none() {
        tags.title = clean(&buf[3..33]);
    }
    if tags.artist.is_none() {
        tags.artist = clean(&buf[33..63]);
    }
    if tags.album.is_none() {
        tags.album = clean(&buf[63..93]);
    }
    if tags.year.is_none() {
        tags.year = clean(&buf[93..97]);
    }
    if tags.track.is_none() && buf[125] == 0 && buf[126] != 0 {
        tags.track = Some(buf[126].to_string());
    }
}

fn version_name(v: Version) -> &'static str {
    match v {
        Version::Mpeg1 => "MPEG-1",
        Version::Mpeg2 => "MPEG-2",
        Version::Mpeg25 => "MPEG-2.5",
    }
}

fn layer_name(l: Layer) -> &'static str {
    match l {
        Layer::I => "Layer I",
        Layer::II => "Layer II",
        Layer::III => "Layer III",
    }
}

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Stereo => "Stereo",
        Mode::JointStereo => "Joint Stereo",
        Mode::DualChannel => "Dual Channel",
        Mode::Mono => "Mono",
    }
}

fn extract_encoder_string(frame: &[u8], h: &Header) -> Option<String> {
    if h.layer != Layer::III {
        return None;
    }
    let base = 4 + h.side_info_len();
    let tag_at = if frame.get(base..base + 4).is_some_and(|w| w == b"Xing" || w == b"Info") {
        base
    } else if h.protected
        && frame
            .get(base + 2..base + 6)
            .is_some_and(|w| w == b"Xing" || w == b"Info")
    {
        base + 2
    } else {
        return None;
    };
    let flags = u32::from_be_bytes(frame.get(tag_at + 4..tag_at + 8)?.try_into().ok()?);
    let mut p = tag_at + 8;
    if flags & 1 != 0 {
        p += 4;
    }
    if flags & 2 != 0 {
        p += 4;
    }
    if flags & 4 != 0 {
        p += 100;
    }
    if flags & 8 != 0 {
        p += 4;
    }
    let enc = frame.get(p..p + 9)?;
    if matches!(&enc[..4], b"LAME" | b"Lavf" | b"Lavc" | b"GOGO" | b"FhG ") {
        let s: String = enc
            .iter()
            .take_while(|&&b| (0x20..=0x7E).contains(&b))
            .map(|&b| b as char)
            .collect();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

struct MpegProbe {
    version: &'static str,
    layer: &'static str,
    mode: &'static str,
    bitrate_kbps: u32,
    is_vbr: bool,
    encoder: Option<String>,
}

fn probe_mpeg_slice(
    buf: &[u8],
    audio_start: u64,
    audio_end: Option<u64>,
    stream_rate: u32,
    stream_channels: u8,
    duration_samples: Option<u64>,
) -> MpegProbe {
    let mut out = MpegProbe {
        version: "MPEG",
        layer: "Audio",
        mode: if stream_channels == 1 { "Mono" } else { "Stereo" },
        bitrate_kbps: 0,
        is_vbr: false,
        encoder: None,
    };

    let mut scan_off = 0usize;
    let mut found_first: Option<(usize, Header)> = None;
    while scan_off + 4 <= buf.len() {
        let Some((rel, h)) = find_frame(&buf[scan_off..]) else {
            break;
        };
        let at = scan_off + rel;
        let after = at + h.frame_len;
        let confirmed = if after + 4 <= buf.len() {
            let mut p = after;
            while p < buf.len() && buf[p] == 0 {
                p += 1;
            }
            if p + 4 <= buf.len() {
                parse_header([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]])
                    .is_ok_and(|n| compatible(&h, &n))
            } else {
                true
            }
        } else {
            after <= buf.len()
        };
        if confirmed {
            found_first = Some((at, h));
            break;
        }
        scan_off = at + 1;
    }

    if let Some((at, h)) = found_first {
        out.version = version_name(h.version);
        out.layer = layer_name(h.layer);
        out.mode = mode_name(h.mode);
        out.bitrate_kbps = h.bitrate / 1000;

        let mut frame_off = at;
        let mut xing_vbr = false;
        let mut xing_audio_bytes: Option<u64> = None;
        if let Some(frame) = buf.get(at..at + h.frame_len) {
            out.encoder = extract_encoder_string(frame, &h);
            if let Some(x) = xing::parse(frame, &h) {
                xing_vbr = x.vbr;
                if x.bytes > 0 {
                    xing_audio_bytes = Some(u64::from(x.bytes).saturating_sub(h.frame_len as u64));
                }
                frame_off = at + h.frame_len;
            }
        }

        // Walk up to 64 audio frames in buffer to detect VBR vs CBR.
        let mut same_br = true;
        let mut first_br = 0u32;
        let mut sum_br = 0u64;
        let mut count = 0u64;
        let mut p = frame_off;
        while count < 64 && p + 4 <= buf.len() {
            let Ok(g) = parse_header([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]) else {
                break;
            };
            if !compatible(&h, &g) || g.frame_len == 0 {
                break;
            }
            if count == 0 {
                first_br = g.bitrate;
                out.mode = mode_name(g.mode);
            }
            same_br &= g.bitrate == first_br;
            sum_br += u64::from(g.bitrate);
            count += 1;
            p += g.frame_len;
        }

        out.is_vbr = xing_vbr || (count > 1 && !same_br);
        if out.is_vbr {
            if let Some(dur) = duration_samples.filter(|&d| d > 0 && stream_rate > 0)
                && let Some(audio_bytes) = xing_audio_bytes.or_else(|| {
                    audio_end.map(|end| end.saturating_sub(audio_start + frame_off as u64))
                })
            {
                let bits = audio_bytes.saturating_mul(8);
                let avg_bps = bits.saturating_mul(u64::from(stream_rate)) / dur;
                out.bitrate_kbps = ((avg_bps + 500) / 1000) as u32;
            } else if let Some(avg) = sum_br.checked_div(count) {
                out.bitrate_kbps = ((avg + 500) / 1000) as u32;
            }
        } else if count > 0 {
            out.bitrate_kbps = first_br / 1000;
        }
    }

    out
}

/// Probe ID3v2 tags and MPEG header metadata from a leading byte buffer (used for stdin `-`).
pub fn probe_track_bytes(
    name: &str,
    data: &[u8],
    stream_rate: u32,
    stream_channels: u8,
    duration_samples: Option<u64>,
    duration_exact: bool,
) -> TrackMeta {
    let mut tags = Id3Tags::default();
    let mut audio_start = 0usize;

    while audio_start + 10 <= data.len() {
        let hdr: [u8; 10] = data[audio_start..audio_start + 10].try_into().unwrap();
        let Some(total_len) = id3v2_len(&hdr) else {
            break;
        };
        let major = hdr[3];
        let flags = hdr[5];
        if tags.tag_version.is_none() {
            tags.tag_version = Some(format!("ID3v2.{major}"));
        }
        let body_size = decode_synchsafe([hdr[6], hdr[7], hdr[8], hdr[9]]).unwrap_or(0) as usize;
        let body_start = audio_start + 10;
        let body_end = body_start.saturating_add(body_size).min(data.len());
        let body = &data[body_start..body_end];
        if (flags & 0x80) != 0 && major < 4 {
            let decoded = undo_unsync(body);
            let mut start = 0usize;
            if (flags & 0x40) != 0 && major == 3 && decoded.len() >= 4 {
                let ext =
                    u32::from_be_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]) as usize;
                start = (4usize.saturating_add(ext)).min(decoded.len());
            }
            parse_id3v2_frames_slice(major, &decoded[start..], &mut tags);
        } else {
            let mut start = 0usize;
            if (flags & 0x40) != 0 && body.len() >= 4 {
                let ext_hdr: [u8; 4] = body[..4].try_into().unwrap();
                if major == 4 {
                    let ext = decode_synchsafe(ext_hdr).unwrap_or(0) as usize;
                    if ext >= 6 {
                        start = ext.min(body.len());
                    }
                } else if major == 3 {
                    let ext = u32::from_be_bytes(ext_hdr) as usize;
                    start = (4usize.saturating_add(ext)).min(body.len());
                }
            }
            parse_id3v2_frames_slice(major, &body[start..], &mut tags);
        }
        let next = audio_start.saturating_add(total_len as usize);
        if next <= audio_start || next >= data.len() {
            audio_start = data.len();
            break;
        }
        audio_start = next;
    }

    let mpeg = probe_mpeg_slice(
        &data[audio_start.min(data.len())..],
        audio_start as u64,
        None,
        stream_rate,
        stream_channels,
        duration_samples,
    );

    TrackMeta {
        filename: sanitize_text(name),
        file_size: 0,
        tags,
        version: mpeg.version,
        layer: mpeg.layer,
        mode: mpeg.mode,
        sample_rate: stream_rate,
        channels: stream_channels,
        bitrate_kbps: mpeg.bitrate_kbps,
        is_vbr: mpeg.is_vbr,
        encoder: mpeg.encoder,
        duration_samples,
        duration_exact,
    }
}

/// Probe ID3 tags and MPEG header/bitrate metadata for a track already opened in `Stream`.
pub fn probe_track(
    path: &Path,
    stream_rate: u32,
    stream_channels: u8,
    duration_samples: Option<u64>,
    duration_exact: bool,
) -> TrackMeta {
    let filename = path
        .file_name()
        .map(|s| sanitize_text(&s.to_string_lossy()))
        .unwrap_or_else(|| sanitize_text(&path.to_string_lossy()));

    let mut tags = Id3Tags::default();
    let mut file_size = 0u64;
    let mut mpeg = MpegProbe {
        version: "MPEG",
        layer: "Audio",
        mode: if stream_channels == 1 { "Mono" } else { "Stereo" },
        bitrate_kbps: 0,
        is_vbr: false,
        encoder: None,
    };

    if let Ok(mut file) = File::open(path) {
        file_size = file.metadata().map(|m| m.len()).unwrap_or(0);

        // 1. Walk any stacked ID3v2 tags at start of file.
        let mut audio_start = 0u64;
        while let Some(next) = parse_one_id3v2(&mut file, audio_start, file_size, &mut tags) {
            if next <= audio_start {
                break;
            }
            audio_start = next;
        }

        // 2. Trailing ID3v1 fallback + compute audio_end (and detect APEv2 if no ID3 tags).
        parse_id3v1(&mut file, file_size, &mut tags);
        let mut audio_end = file_size;
        if file_size > 0 {
            let tail_n = file_size.min(160) as usize;
            if file.seek(SeekFrom::Start(file_size - tail_n as u64)).is_ok() {
                let mut tail = [0u8; 160];
                let got = read_exact_or_eof(&mut file, &mut tail[..tail_n]);
                let tlen = trailing_tags_len(&tail[..got], file_size);
                if tags.tag_version.is_none()
                    && tail[..got].windows(8).any(|w| w == b"APETAGEX")
                {
                    tags.tag_version = Some("APEv2".to_string());
                }
                if file_size - tlen > audio_start {
                    audio_end = file_size - tlen;
                }
            }
        }

        // 3. Scan for first confirmed frame and inspect Xing/VBRI + up to 64 frames for CBR/VBR.
        if file.seek(SeekFrom::Start(audio_start)).is_ok() {
            let scan_cap = (audio_end.saturating_sub(audio_start)).min(192 * 1024) as usize;
            let mut buf = vec![0u8; scan_cap];
            let got = read_exact_or_eof(&mut file, &mut buf);
            buf.truncate(got);
            mpeg = probe_mpeg_slice(
                &buf,
                audio_start,
                Some(audio_end),
                stream_rate,
                stream_channels,
                duration_samples,
            );
        }
    }

    TrackMeta {
        filename,
        file_size,
        tags,
        version: mpeg.version,
        layer: mpeg.layer,
        mode: mpeg.mode,
        sample_rate: stream_rate,
        channels: stream_channels,
        bitrate_kbps: mpeg.bitrate_kbps,
        is_vbr: mpeg.is_vbr,
        encoder: mpeg.encoder,
        duration_samples,
        duration_exact,
    }
}

/// Expand CLI / drag-and-drop paths (files, directories, or `-` for stdin) into a playlist.
pub fn collect_inputs(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p == Path::new("-") {
            out.push(p.clone());
        } else if p.is_dir() {
            collect_dir(p, &mut out);
        } else if p.exists() {
            out.push(p.clone());
        }
    }
    out
}

fn is_mpeg_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("mp3")
                || ext.eq_ignore_ascii_case("mp2")
                || ext.eq_ignore_ascii_case("mp1")
                || ext.eq_ignore_ascii_case("mpa")
        })
}

fn collect_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    items.sort();
    for item in items {
        if item.is_dir() {
            collect_dir(&item, out);
        } else if is_mpeg_ext(&item) {
            out.push(item);
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synchsafe_and_unsync() {
        assert_eq!(decode_synchsafe([0, 0, 1, 0]), Some(128));
        assert_eq!(decode_synchsafe([0, 0, 0x80, 0]), None);
        assert_eq!(undo_unsync(&[0xFF, 0x00, 0xE0, 0xFF, 0x00, 0x00]), vec![0xFF, 0xE0, 0xFF, 0x00]);
    }

    #[test]
    fn text_frame_encodings() {
        // Latin-1
        assert_eq!(decode_id3_text_frame(b"\x00Caf\xe9\x00"), Some("Café".to_string()));
        // Windows-1252 smart apostrophe & em-dash in enc=0 (must not drop 0x92/0x97 as C1 controls)
        assert_eq!(
            decode_id3_text_frame(b"\x00Don\x92t Stop \x97 Live\x00"),
            Some("Don\u{2019}t Stop \u{2014} Live".to_string())
        );
        // UTF-8 mislabeled as enc=0 (must decode as UTF-8 instead of `CafÃ©` mojibake)
        assert_eq!(
            decode_id3_text_frame(b"\x00Caf\xc3\xa9\x00"),
            Some("Café".to_string())
        );
        // UTF-8 with BOM + ANSI escape + BiDi override
        assert_eq!(
            decode_id3_text_frame(b"\x03\xef\xbb\xbfHello \x1b[31m\xe2\x80\xaeWorld\0"),
            Some("Hello [31mWorld".to_string())
        );
        // UTF-8 multi-value (ID3v2.4 NUL-separated)
        assert_eq!(
            decode_id3_text_frame(b"\x03Artist A\0Artist B\0"),
            Some("Artist A, Artist B".to_string())
        );
        // UTF-16 LE with BOM
        assert_eq!(
            decode_id3_text_frame(&[1, 0xFF, 0xFE, b'A', 0, b'B', 0, 0, 0]),
            Some("AB".to_string())
        );
        // UTF-16 BE
        assert_eq!(
            decode_id3_text_frame(&[2, 0, b'X', 0, b'Y']),
            Some("XY".to_string())
        );
        // UTF-16 BE without BOM in enc=1 (heuristic detection)
        assert_eq!(
            decode_id3_text_frame(&[1, 0, b'H', 0, b'i']),
            Some("Hi".to_string())
        );
    }

    #[test]
    fn parse_v23_slice() {
        let mut frame = Vec::new();
        // TIT2 "Song"
        frame.extend_from_slice(b"TIT2");
        frame.extend_from_slice(&5u32.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.push(3);
        frame.extend_from_slice(b"Song");
        // TPE1 "Band"
        frame.extend_from_slice(b"TPE1");
        frame.extend_from_slice(&5u32.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.push(0);
        frame.extend_from_slice(b"Band");
        // TDRC "2026-12-27"
        frame.extend_from_slice(b"TDRC");
        frame.extend_from_slice(&11u32.to_be_bytes());
        frame.extend_from_slice(&[0, 0]);
        frame.push(3);
        frame.extend_from_slice(b"2026-12-27");

        let mut tags = Id3Tags::default();
        parse_id3v2_frames_slice(3, &frame, &mut tags);
        assert_eq!(tags.title.as_deref(), Some("Song"));
        assert_eq!(tags.artist.as_deref(), Some("Band"));
        assert_eq!(tags.year.as_deref(), Some("2026"));
    }
}
