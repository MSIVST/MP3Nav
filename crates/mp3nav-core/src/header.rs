//! Frame header parsing (ISO 11172-3 2.4.1.3, 13818-3 LSF, MPEG-2.5 extension).

use core::num::NonZeroU32;

use crate::crc::crc16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    Mpeg1,
    Mpeg2,
    Mpeg25,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    I,
    II,
    III,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Stereo,
    JointStereo,
    DualChannel,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderError {
    NoSync,
    Reserved,
    FreeFormat,
    BadBitrate,
    BadSampleRate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: Version,
    pub layer: Layer,
    pub protected: bool,
    /// bit/s
    pub bitrate: u32,
    pub sample_rate: u32,
    pub padding: bool,
    pub mode: Mode,
    pub mode_extension: u8,
    /// Emphasis field (`b[3] & 3`): 0 = none, 1 = 50/15 us, 2 = reserved, 3 = CCITT J.17.
    pub emphasis: u8,
    pub frame_len: usize,
}

// Bitrates in kbit/s, index 1..=14 (SPEC 4.1).
const BR_M1_L1: [u16; 14] = [
    32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
];
const BR_M1_L2: [u16; 14] = [
    32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
];
const BR_M1_L3: [u16; 14] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const BR_LSF_L1: [u16; 14] = [
    32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
];
const BR_LSF_L23: [u16; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

const SR_M1: [u32; 3] = [44_100, 48_000, 32_000];
const SR_M2: [u32; 3] = [22_050, 24_000, 16_000];
const SR_M25: [u32; 3] = [11_025, 12_000, 8_000];

impl Header {
    pub fn channels(&self) -> usize {
        if self.mode == Mode::Mono { 1 } else { 2 }
    }

    /// Granules per frame (Layer III: 2 for MPEG-1, 1 for LSF).
    pub fn granules(&self) -> usize {
        if self.is_lsf() { 1 } else { 2 }
    }

    pub fn samples_per_frame(&self) -> usize {
        match self.layer {
            Layer::I => 384,
            Layer::II => 1152,
            Layer::III => 576 * self.granules(),
        }
    }

    /// Layer III side information length in bytes; 0 for other layers.
    pub fn side_info_len(&self) -> usize {
        if self.layer != Layer::III {
            return 0;
        }
        match (self.is_lsf(), self.mode == Mode::Mono) {
            (false, false) => 32,
            (false, true) => 17,
            (true, false) => 17,
            (true, true) => 9,
        }
    }

    pub fn is_lsf(&self) -> bool {
        self.version != Version::Mpeg1
    }
}

/// Same version, layer, sample rate and channel count (bitrate, padding and joint-stereo mode may differ).
pub fn compatible(a: &Header, b: &Header) -> bool {
    a.version == b.version
        && a.layer == b.layer
        && a.sample_rate == b.sample_rate
        && a.channels() == b.channels()
}

pub fn parse_header(b: [u8; 4]) -> Result<Header, HeaderError> {
    if b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
        return Err(HeaderError::NoSync);
    }
    let version = match (b[1] >> 3) & 3 {
        3 => Version::Mpeg1,
        2 => Version::Mpeg2,
        0 => Version::Mpeg25,
        _ => return Err(HeaderError::Reserved),
    };
    let layer = match (b[1] >> 1) & 3 {
        3 => Layer::I,
        2 => Layer::II,
        1 => Layer::III,
        _ => return Err(HeaderError::Reserved),
    };
    let protected = b[1] & 1 == 0;
    let br_idx = (b[2] >> 4) as usize;
    let sr_idx = ((b[2] >> 2) & 3) as usize;
    let padding = (b[2] >> 1) & 1 == 1;
    if br_idx == 0 {
        return Err(HeaderError::FreeFormat);
    }
    if br_idx == 15 {
        return Err(HeaderError::BadBitrate);
    }
    if sr_idx == 3 {
        return Err(HeaderError::BadSampleRate);
    }
    let table = match (version, layer) {
        (Version::Mpeg1, Layer::I) => &BR_M1_L1,
        (Version::Mpeg1, Layer::II) => &BR_M1_L2,
        (Version::Mpeg1, Layer::III) => &BR_M1_L3,
        (_, Layer::I) => &BR_LSF_L1,
        _ => &BR_LSF_L23,
    };
    // br_idx is 1..=14 here; `get` and the non-zero rate keep this function free of panic
    // paths (SPEC 3), which the compiler cannot prove from the table contents.
    let Some(&kbps) = table.get(br_idx - 1) else {
        return Err(HeaderError::BadBitrate);
    };
    let bitrate = kbps as u32 * 1000;
    let sample_rate = match version {
        Version::Mpeg1 => SR_M1[sr_idx],
        Version::Mpeg2 => SR_M2[sr_idx],
        Version::Mpeg25 => SR_M25[sr_idx],
    };
    let Some(rate) = NonZeroU32::new(sample_rate) else {
        return Err(HeaderError::BadSampleRate);
    };
    let mode = match b[3] >> 6 {
        0 => Mode::Stereo,
        1 => Mode::JointStereo,
        2 => Mode::DualChannel,
        _ => Mode::Mono,
    };
    let mode_extension = (b[3] >> 4) & 3;
    let emphasis = b[3] & 3;
    let pad = padding as u32;
    let frame_len = match (layer, version) {
        (Layer::I, _) => (12 * bitrate / rate + pad) * 4,
        (Layer::III, Version::Mpeg2 | Version::Mpeg25) => 72 * bitrate / rate + pad,
        _ => 144 * bitrate / rate + pad,
    } as usize;
    Ok(Header {
        version,
        layer,
        protected,
        bitrate,
        sample_rate,
        padding,
        mode,
        mode_extension,
        emphasis,
        frame_len,
    })
}

/// First offset whose 4 bytes parse as a valid header.
///
/// The fields that parse_header rejects most
/// candidates by are tested inline before it is called: SPEC 7 allows 16 instructions per byte of
/// junk, and a call per byte costs more (a run of 0xFF bytes passes the sync test).
pub fn find_frame(data: &[u8]) -> Option<(usize, Header)> {
    data.windows(4).enumerate().find_map(|(i, w)| {
        if w[0] != 0xFF {
            return None;
        }
        let (b1, b2) = (w[1], w[2]);
        if matches!(b2 >> 4, 0 | 15)
            || b1 & 0xE0 != 0xE0
            || (b1 >> 3) & 3 == 1
            || (b1 >> 1) & 3 == 0
            || (b2 >> 2) & 3 == 3
        {
            return None;
        }
        parse_header([0xFF, b1, b2, w[3]]).ok().map(|h| (i, h))
    })
}

/// Layer III CRC check: `None` if the frame is unprotected (or not Layer III, or too short).
pub fn crc_ok(frame: &[u8], h: &Header) -> Option<bool> {
    if !h.protected || h.layer != Layer::III {
        return None;
    }
    let end = 6 + h.side_info_len();
    if frame.len() < end {
        return None;
    }
    let stored = u16::from_be_bytes([frame[4], frame[5]]);
    // The CRC covers header bytes 2-3, then the side info (skipping the stored CRC).
    let n = h.side_info_len();
    let mut buf = [0u8; 34];
    buf[..2].copy_from_slice(&frame[2..4]);
    buf[2..2 + n].copy_from_slice(&frame[6..end]);
    let crc = crc16(&buf[..2 + n]);
    Some(crc == stored)
}
