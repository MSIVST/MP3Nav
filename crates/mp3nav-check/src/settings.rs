//! The stream fuzz target's settings prefix (plan 4, task 2): the first 8 bytes of an input to
//! `check_stream` select the window size, the read pattern, seekability, the read capacity and up
//! to three seek targets. Missing bytes read as 0, so short inputs are valid settings too.

/// How the read callback splits the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reads {
    /// Each read fills the buffer offered.
    Whole,
    /// One byte per read.
    One,
    /// Ragged read sizes, cycling 1, 7, 3, 4096, 2 (as in the host tests' `Ragged`).
    Ragged,
}

impl Reads {
    /// The name `check_files --print-settings` prints.
    pub fn name(self) -> &'static str {
        match self {
            Reads::Whole => "whole",
            Reads::One => "one",
            Reads::Ragged => "ragged",
        }
    }
}

/// One `check_stream` run's settings, decoded from an input's first 8 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Input window bytes.
    pub window: usize,
    /// How the source delivers bytes.
    pub reads: Reads,
    /// Forward-only source (no length, no seeks); the seek list is then empty.
    pub forward: bool,
    /// Samples per channel per `read` call.
    pub capacity: usize,
    /// Seek targets in output samples, in the order `check_stream` seeks to them (after open,
    /// before the final read to the end).
    pub seeks: Vec<u64>,
}

const WINDOWS: [usize; 4] = [4096, 4099, 6144, 8192];
const READS: [Reads; 4] = [Reads::Whole, Reads::One, Reads::Ragged, Reads::Whole];
const CAPACITIES: [usize; 4] = [1, 577, 1152, 4608];

impl Settings {
    /// Splits `data` into settings and the byte stream after them (byte 8 on).
    ///
    /// | Bits | Meaning |
    /// |---|---|
    /// | `b0 & 3` | window: [4096, 4099, 6144, 8192] |
    /// | `b1 & 3` | reads: [whole, one-byte, ragged, whole] |
    /// | `b1 & 4` | forward-only source |
    /// | `(b1 >> 4) & 3` | capacity, in samples per channel: [1, 577, 1152, 4608] |
    /// | `b1 >> 6` | number of seeks, 0-3 (none on a forward-only source) |
    /// | `b2..b8` | three u16 LE values `v`: the target is `u64::MAX` when `v == 0xFFFF`, |
    /// | | 4,000,000,000 when `v == 0xFFFE`, else `v * 8` |
    pub fn parse(data: &[u8]) -> (Settings, &[u8]) {
        let byte = |i: usize| data.get(i).copied().unwrap_or(0);
        let (b0, b1) = (byte(0), byte(1));
        let forward = b1 & 4 != 0;
        let nseeks = if forward { 0 } else { usize::from(b1 >> 6) };
        let mut seeks = Vec::with_capacity(nseeks);
        for i in 0..nseeks {
            let v = u16::from(byte(2 + 2 * i)) | u16::from(byte(3 + 2 * i)) << 8;
            seeks.push(match v {
                0xFFFF => u64::MAX,
                0xFFFE => 4_000_000_000,
                _ => u64::from(v) * 8,
            });
        }
        let settings = Settings {
            window: WINDOWS[usize::from(b0 & 3)],
            reads: READS[usize::from(b1 & 3)],
            forward,
            capacity: CAPACITIES[usize::from((b1 >> 4) & 3)],
            seeks,
        };
        (settings, data.get(8..).unwrap_or(&[]))
    }

    /// The `Params` of a run under these settings (`lib.rs`).
    pub fn params(&self) -> crate::Params {
        crate::Params {
            window: self.window,
            reads: self.reads,
            forward: self.forward,
            capacity: self.capacity,
        }
    }
}

/// The six fixed setting prefixes `check_files` (without `--settings`) and the regress tests run
/// every stream input under (plan 4, task 2). Labels name the decoded settings.
pub const FIXED_PREFIXES: [(&str, &[u8]); 6] = [
    ("8192/whole/seekable/cap1", &[0x03, 0x00]),
    (
        "8192/whole/seekable/cap4608/seeks1000,30000,4e9",
        &[0x03, 0xF0, 0x7D, 0x00, 0xA6, 0x0E, 0xFE, 0xFF],
    ),
    ("4096/one/forward/cap1152", &[0x00, 0x25]),
    (
        "4099/ragged/seekable/cap577/seek960",
        &[0x01, 0x52, 0x78, 0x00],
    ),
    (
        "6144/whole/seekable/cap4608/seeksMAX,16384",
        &[0x02, 0xB0, 0xFF, 0xFF, 0x00, 0x08],
    ),
    ("4096/ragged/seekable/cap577", &[0x00, 0x12]),
];
