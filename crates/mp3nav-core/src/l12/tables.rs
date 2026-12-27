//! Layer I and II quantiser and allocation tables (SPEC 4.3; rows cross-checked against minimp3).

use crate::header::{Header, Mode, Version};

/// One quantiser: its level count and the width of its codeword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quant {
    pub levels: u32,
    /// Codeword width: 5, 7 or 10 for the grouped 3, 5 and 9 levels (three samples per
    /// codeword), log2(levels + 1) otherwise.
    pub bits: u32,
    pub grouped: bool,
}

impl Quant {
    fn from_levels(levels: u32) -> Quant {
        match levels {
            3 => Quant {
                levels,
                bits: 5,
                grouped: true,
            },
            5 => Quant {
                levels,
                bits: 7,
                grouped: true,
            },
            9 => Quant {
                levels,
                bits: 10,
                grouped: true,
            },
            _ => Quant {
                levels,
                bits: (levels + 1).trailing_zeros(),
                grouped: false,
            },
        }
    }
}

/// Layer I: allocation 1-14 gives 2^(alloc+1) - 1 levels in alloc + 1 bits; 0 and 15 give `None`.
#[optimize(size)]
pub fn layer1_quant(alloc: u32) -> Option<Quant> {
    if (1..=14).contains(&alloc) {
        Some(Quant {
            levels: (1 << (alloc + 1)) - 1,
            bits: alloc + 1,
            grouped: false,
        })
    } else {
        None
    }
}

// Rows A-H of SPEC 4.3: quantiser levels for allocation index 1, 2, ...
const ROW_A: &[u32] = &[
    3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535,
];
const ROW_B: &[u32] = &[
    3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65535,
];
const ROW_C: &[u32] = &[3, 5, 7, 9, 15, 31, 65535];
const ROW_D: &[u32] = &[3, 5, 65535];
const ROW_E: &[u32] = &[
    3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767,
];
const ROW_F: &[u32] = &[3, 5, 9, 15, 31, 63, 127];
const ROW_G: &[u32] = &[
    3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383,
];
const ROW_H: &[u32] = &[3, 5, 9];

/// Rows indexed A = 0 ... H = 7, with their allocation bits.
const ROWS: [(&[u32], u32); 8] = [
    (ROW_A, 4),
    (ROW_B, 4),
    (ROW_C, 3),
    (ROW_D, 2),
    (ROW_E, 4),
    (ROW_F, 3),
    (ROW_G, 4),
    (ROW_H, 2),
];
const A: u8 = 0;
const B: u8 = 1;
const C: u8 = 2;
const D: u8 = 3;
const E: u8 = 4;
const F: u8 = 5;
const G: u8 = 6;
const H: u8 = 7;

/// A Layer II allocation table: `sblimit` subbands, each using one of the rows A-H.
pub struct Layer2Table {
    pub sblimit: usize,
    rows: [u8; 32],
}

/// Builds a table from (row, subband count) runs.
const fn build(runs: &[(u8, usize)]) -> Layer2Table {
    let mut rows = [0u8; 32];
    let mut n = 0;
    let mut r = 0;
    while r < runs.len() {
        let mut k = 0;
        while k < runs[r].1 {
            rows[n] = runs[r].0;
            n += 1;
            k += 1;
        }
        r += 1;
    }
    Layer2Table { sblimit: n, rows }
}

static B2A: Layer2Table = build(&[(A, 3), (B, 8), (C, 12), (D, 4)]);
static B2B: Layer2Table = build(&[(A, 3), (B, 8), (C, 12), (D, 7)]);
static B2C: Layer2Table = build(&[(E, 2), (F, 6)]);
static B2D: Layer2Table = build(&[(E, 2), (F, 10)]);
static B1_LSF: Layer2Table = build(&[(G, 4), (F, 7), (H, 19)]);

impl Layer2Table {
    fn row(&self, sb: usize) -> Option<(&'static [u32], u32)> {
        if sb >= self.sblimit {
            return None;
        }
        let id = *self.rows.get(sb)?;
        ROWS.get(id as usize).copied()
    }

    /// Allocation bits of subband `sb`; 0 at and above `sblimit`.
    #[optimize(size)]
    pub fn nbal(&self, sb: usize) -> u32 {
        self.row(sb).map_or(0, |(_, nbal)| nbal)
    }

    /// Quantiser of allocation `index` in subband `sb`; `None` for index 0, `sb >= sblimit` and
    /// an index the row does not define.
    #[optimize(size)]
    pub fn quant(&self, sb: usize, index: u32) -> Option<Quant> {
        let (levels, nbal) = self.row(sb)?;
        if index == 0 || index >= 1 << nbal {
            return None;
        }
        let l = *levels.get(index as usize - 1)?;
        Some(Quant::from_levels(l))
    }
}

/// The table for a Layer II header (SPEC 4.3 selection rule).
#[optimize(size)]
pub fn layer2_table(h: &Header) -> &'static Layer2Table {
    if h.version != Version::Mpeg1 {
        return &B1_LSF;
    }
    let kbps = h.bitrate / 1000 / if h.mode == Mode::Mono { 1 } else { 2 };
    if kbps < 56 {
        if h.sample_rate == 32_000 { &B2D } else { &B2C }
    } else if kbps >= 96 && h.sample_rate != 48_000 {
        &B2B
    } else {
        &B2A
    }
}
