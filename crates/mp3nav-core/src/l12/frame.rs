//! Layer I and II frame parsing and per-granule subband samples (SPEC 4.1 CRC, 4.3, 7).
//!
//! `parse` reads every field before the samples (allocation, `scfsi`, scalefactor indices), checks
//! the SPEC 7 rules and the CRC, and keeps the indices in `Side`. Every granule has the same size
//! (the allocation holds for all 12), so `granule` finds granule `g` at
//! `samples_at + g * granule_bits` and decodes it without the ones before it.

use super::requant::dequantize;
use super::tables::{Quant, layer1_quant, layer2_table};
use crate::bits::BitReader;
use crate::crc::crc16_bits;
use crate::header::{Header, Layer, Mode};

/// Why a frame is dropped (SPEC 7). A scalefactor index of 63 is not an error: it decodes by the
/// formula (SPEC 4.3, ledger R9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    /// A Layer I allocation of 15.
    Layer1Alloc15,
    /// The fields, allocation through the last sample, need more bits than the frame holds (also
    /// returned for a Layer III header, which this module does not parse).
    TooFewBits,
}

/// Allocation and scalefactor indices of a parsed frame, per channel and subband. Above the bound
/// both channels hold the shared allocation. Scalefactors are kept per part (Layer I uses part 0).
#[derive(Clone, Copy, Default)]
pub struct Side {
    alloc: [[u8; 32]; 2],
    scf: [[[u8; 4]; 32]; 2],
}

impl Side {
    fn alloc(&self, ch: usize, sb: usize) -> u32 {
        self.alloc[ch & 1][sb & 31] as u32
    }

    fn set_alloc(&mut self, ch: usize, sb: usize, a: u32) {
        self.alloc[ch & 1][sb & 31] = a as u8;
    }

    fn scf(&self, ch: usize, sb: usize, part: usize) -> u32 {
        self.scf[ch & 1][sb & 31][part & 3] as u32
    }

    fn set_scf(&mut self, ch: usize, sb: usize, part: usize, s: u32) {
        self.scf[ch & 1][sb & 31][part & 3] = s as u8;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsed {
    /// Bit offset of granule 0's samples in the frame.
    pub samples_at: usize,
    /// Bits of each of the 12 granules.
    pub granule_bits: usize,
    /// `None` when the frame is unprotected.
    pub crc_ok: Option<bool>,
}

/// Subbands coded: 32 for Layer I, `sblimit` for Layer II.
fn limit_of(h: &Header) -> usize {
    if h.layer == Layer::I {
        32
    } else {
        layer2_table(h).sblimit
    }
}

/// First subband that both channels share (SPEC 4.3); `limit` at most.
fn bound_of(h: &Header, limit: usize) -> usize {
    let b = if h.mode == Mode::JointStereo {
        4 * (h.mode_extension as usize + 1)
    } else {
        32
    };
    b.min(limit)
}

fn quant_of(h: &Header, a: u32, sb: usize) -> Option<Quant> {
    if h.layer == Layer::I {
        layer1_quant(a)
    } else {
        layer2_table(h).quant(sb, a)
    }
}

/// Parses the fields before the samples of the whole `frame` (header included) into `side`.
/// `side` is cleared first. Any `frame` length is accepted: bits past the end read as 0 and make
/// the frame `TooFewBits` unless the fields still fit.
#[inline(never)]
#[cfg_attr(target_arch = "arm", optimize(size))]
pub fn parse(frame: &[u8], h: &Header, side: &mut Side) -> Result<Parsed, Invalid> {
    *side = Side::default();
    let l1 = match h.layer {
        Layer::I => true,
        Layer::II => false,
        Layer::III => return Err(Invalid::TooFewBits),
    };
    let nch = h.channels();
    let limit = limit_of(h);
    let bound = bound_of(h, limit);
    let table = layer2_table(h);
    let start = if h.protected { 48 } else { 32 };
    let mut rd = BitReader::at(frame, start);

    // Allocation: channel 0, then 1, below the bound; one shared field above it.
    for sb in 0..limit {
        let nbits = if l1 { 4 } else { table.nbal(sb) };
        let coded = if sb < bound { nch } else { 1 };
        for ch in 0..coded {
            let a = rd.read(nbits);
            if l1 && a == 15 {
                return Err(Invalid::Layer1Alloc15);
            }
            side.set_alloc(ch, sb, a);
        }
        if sb >= bound && nch == 2 {
            let a = side.alloc(0, sb);
            side.set_alloc(1, sb, a);
        }
    }

    // Layer II scfsi, 2 bits per allocated subband and channel.
    let mut scfsi = [[0u8; 32]; 2];
    if !l1 {
        for sb in 0..limit {
            for ch in 0..nch {
                if side.alloc(ch, sb) != 0 {
                    scfsi[ch & 1][sb & 31] = rd.read(2) as u8;
                }
            }
        }
    }
    let crc_end = rd.pos();

    // Scalefactor indices, subband outer and channel inner.
    for sb in 0..limit {
        for ch in 0..nch {
            if side.alloc(ch, sb) == 0 {
                continue;
            }
            if l1 {
                let s = rd.read(6);
                side.set_scf(ch, sb, 0, s);
                continue;
            }
            let (p0, p1, p2) = match scfsi[ch & 1][sb & 31] {
                0 => (rd.read(6), rd.read(6), rd.read(6)),
                1 => {
                    let x = rd.read(6);
                    (x, x, rd.read(6))
                }
                2 => {
                    let x = rd.read(6);
                    (x, x, x)
                }
                _ => {
                    // scfsi 3: the second value serves parts 1 and 2.
                    let x = rd.read(6);
                    let y = rd.read(6);
                    (x, y, y)
                }
            };
            side.set_scf(ch, sb, 0, p0);
            side.set_scf(ch, sb, 1, p1);
            side.set_scf(ch, sb, 2, p2);
        }
    }
    let samples_at = rd.pos();

    // Bits of one granule: one codeword set per allocated subband (once above the bound).
    let mut granule_bits = 0usize;
    for sb in 0..limit {
        let coded = if sb < bound { nch } else { 1 };
        for ch in 0..coded {
            if let Some(q) = quant_of(h, side.alloc(ch, sb), sb) {
                let words = if l1 || q.grouped { 1 } else { 3 };
                granule_bits += q.bits as usize * words;
            }
        }
    }
    if samples_at + 12 * granule_bits > 8 * frame.len() {
        return Err(Invalid::TooFewBits);
    }

    let crc_ok = if h.protected {
        // Header bytes 2-3, then the allocation (and scfsi) bits, which follow the stored CRC.
        let mut hdr = BitReader::at(frame, 16);
        let head = [hdr.read(8) as u8, hdr.read(8) as u8];
        let mut crc = crc16_bits(0xFFFF, &head, 16);
        let mut buf = [0u8; 64];
        let mut src = BitReader::at(frame, start);
        for b in buf.iter_mut() {
            *b = src.read(8) as u8;
        }
        let nbits = (crc_end - start).min(8 * buf.len());
        crc = crc16_bits(crc, &buf, nbits);
        let stored = BitReader::at(frame, 32).read(16) as u16;
        Some(crc == stored)
    } else {
        None
    };
    Ok(Parsed {
        samples_at,
        granule_bits,
        crc_ok,
    })
}

/// Decodes granule `g` (0-11) of a frame `parse` accepted into Q26 subband samples
/// `out[ch * 3 + slot]`, for each channel and each of the returned number of slots (1 for Layer I,
/// 3 for Layer II). Unallocated subbands are 0. Returns 0 and writes nothing when `g > 11`,
/// `out.len() < 3 * h.channels()` or the header is Layer III.
#[inline(never)]
#[cfg_attr(target_arch = "arm", optimize(size))]
pub fn granule(
    frame: &[u8],
    h: &Header,
    side: &Side,
    p: &Parsed,
    g: usize,
    out: &mut [[i32; 32]],
) -> usize {
    let nch = h.channels();
    let l1 = match h.layer {
        Layer::I => true,
        Layer::II => false,
        Layer::III => return 0,
    };
    if g > 11 || out.len() < 3 * nch {
        return 0;
    }
    let slots = if l1 { 1 } else { 3 };
    for ch in 0..nch {
        for slot in 0..slots {
            if let Some(o) = out.get_mut(ch * 3 + slot) {
                *o = [0; 32];
            }
        }
    }
    let limit = limit_of(h);
    let bound = bound_of(h, limit);
    let part = if l1 { 0 } else { g / 4 };
    let at = p
        .samples_at
        .saturating_add(g.saturating_mul(p.granule_bits))
        .min(8 * frame.len());
    let mut rd = BitReader::at(frame, at);

    for sb in 0..limit {
        let coded = if sb < bound { nch } else { 1 };
        for c in 0..coded {
            let Some(q) = quant_of(h, side.alloc(c, sb), sb) else {
                continue;
            };
            let l = q.levels.max(1);
            let mut v = [0u32; 4];
            if l1 {
                v[0] = rd.read(q.bits);
            } else if q.grouped {
                // c = v0 + L v1 + L^2 v2; v2 may exceed L - 1 for the unused codes.
                let w = rd.read(q.bits);
                v = [w % l, (w / l) % l, (w / l) / l, 0];
            } else {
                for x in v.iter_mut().take(3) {
                    *x = rd.read(q.bits);
                }
            }
            // Below the bound the samples belong to channel c; above it, to both channels.
            let (first, end) = if sb < bound { (c, c + 1) } else { (0, nch) };
            for ch in first..end {
                let scf = side.scf(ch, sb, part);
                for slot in 0..slots {
                    if let Some(o) = out.get_mut(ch * 3 + slot) {
                        o[sb & 31] = dequantize(v[slot & 3], q.levels, scf);
                    }
                }
            }
        }
    }
    slots
}
