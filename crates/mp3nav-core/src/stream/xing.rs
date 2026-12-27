//! The Xing/Info tag frame and its LAME extension, or a VBRI tag frame (SPEC 6.1, open step 4).

use crate::header::{Header, Layer};

/// Fields of a Xing/Info tag. All zero = nothing present.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Xing {
    /// `Xing` (true) rather than `Info`.
    pub vbr: bool,
    /// Frame count F; 0 = absent.
    pub frames: u32,
    /// Byte count B (counts the tag frame); 0 = absent.
    pub bytes: u32,
    pub has_toc: bool,
    pub toc: [u8; 100],
    /// The LAME extension (`LAME`, `Lavf` or `Lavc`) is present.
    pub lame: bool,
    /// Encoder delay D (12 bits); 0 = absent.
    pub delay: u16,
    /// Encoder padding P (12 bits); 0 = absent.
    pub padding: u16,
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    let w = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([
        *w.first()?,
        *w.get(1)?,
        *w.get(2)?,
        *w.get(3)?,
    ]))
}

/// The tag id at `at`: `Some(vbr)` for `Xing` (true) or `Info` (false).
fn id_at(frame: &[u8], at: usize) -> Option<bool> {
    match frame.get(at..at.checked_add(4)?)? {
        b"Xing" => Some(true),
        b"Info" => Some(false),
        _ => None,
    }
}

/// Where a Fraunhofer VBRI tag's id starts: 32 bytes after the header, in every mode.
const VBRI_AT: usize = 36;

/// A VBRI tag, as Xing fields: VBR, B from its byte count (which counts the tag frame), F from its
/// frame count less the tag frame. Its delay and TOC are not used (SPEC 6.1, open step 4).
#[optimize(size)]
fn vbri(frame: &[u8]) -> Option<Xing> {
    if frame.get(VBRI_AT..VBRI_AT + 4)? != b"VBRI" {
        return None;
    }
    Some(Xing {
        vbr: true,
        bytes: be32(frame, VBRI_AT + 10).unwrap_or(0),
        frames: be32(frame, VBRI_AT + 14).unwrap_or(0).saturating_sub(1),
        ..Xing::default()
    })
}

/// Parses the tag of a Layer III first frame (`frame` is the whole frame); `None` when it is not
/// a tag frame. A Xing/Info tag is looked for first, then a VBRI tag.
#[optimize(size)]
pub fn parse(frame: &[u8], h: &Header) -> Option<Xing> {
    if h.layer != Layer::III {
        return None;
    }
    let plain = 4 + h.side_info_len();
    let (at, vbr) = match (id_at(frame, plain), h.protected) {
        (Some(v), _) => (plain, v),
        (None, true) if let Some(v) = id_at(frame, plain + 2) => (plain + 2, v),
        _ => return vbri(frame),
    };
    let mut x = Xing {
        vbr,
        frames: 0,
        bytes: 0,
        has_toc: false,
        toc: [0; 100],
        lame: false,
        delay: 0,
        padding: 0,
    };
    let flags = be32(frame, at + 4)?;
    let mut p = at + 8;
    if flags & 1 != 0 {
        x.frames = be32(frame, p).unwrap_or(0);
        p += 4;
    }
    if flags & 2 != 0 {
        x.bytes = be32(frame, p).unwrap_or(0);
        p += 4;
    }
    if flags & 4 != 0 {
        if let Some(t) = frame.get(p..p + 100) {
            x.toc.copy_from_slice(t);
            x.has_toc = true;
        }
        p += 100;
    }
    if flags & 8 != 0 {
        p += 4;
    }
    if let (Some(enc), Some(e)) = (frame.get(p..p + 4), frame.get(p..p + 24))
        && matches!(enc, b"LAME" | b"Lavf" | b"Lavc")
    {
        let b21 = u16::from(*e.get(21)?);
        let b22 = u16::from(*e.get(22)?);
        let b23 = u16::from(*e.get(23)?);
        x.lame = true;
        x.delay = b21 << 4 | b22 >> 4;
        x.padding = (b22 & 0xF) << 8 | b23;
    }
    Some(x)
}

impl Default for Xing {
    /// The all-zero state: nothing present.
    fn default() -> Self {
        Xing {
            vbr: false,
            frames: 0,
            bytes: 0,
            has_toc: false,
            toc: [0; 100],
            lame: false,
            delay: 0,
            padding: 0,
        }
    }
}
