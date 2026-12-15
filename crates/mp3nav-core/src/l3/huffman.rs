//! Layer III Huffman decoding of the spectral values (ISO/IEC 11172-3 2.4.1.7, 2.4.2.7, Annex B;
//! SPEC 4.2 and 7).
use crate::bits::WordReader;
use crate::header::Header;
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::huffman::{LUT, LUT_LEVELS, LUT_ROOT, linbits};
use crate::tables::sfb;

/// Leaf flag of a `LUT` entry (format: `tables::huffman::LUT`).
const LEAF: u16 = 0x8000;

/// Decodes the big_values pairs and then the count1 quads of one granule and channel into `is`,
/// reading `br` up to bit `end` (where the granule's part2_3_length ends).
///
/// A pair or quad that would need bits past `end` is not decoded, and decoding stops there; so
/// does count1 decoding at line 576 or `end`. Count1 values past line 575 are dropped. Lines not
/// decoded are 0. Returns the line after the last decoded one (<= 576).
pub fn decode(
    br: &mut WordReader,
    end: usize,
    gc: &GranuleChannel,
    h: &Header,
    is: &mut [i32; 576],
) -> usize {
    let big = (2 * gc.big_values as usize).min(576);
    // Region1 and region2 starts (2.4.2.7). Pure short blocks: region1 after 3 short bands of
    // each window; mixed blocks: after the first 8 bands of the mixed layout (R7a); neither has
    // a region2. Otherwise long-band starts; a band past the table means 576.
    let short_blocks = gc.window_switching && gc.block_type == 2;
    let (r1, r2) = if short_blocks && !gc.mixed_block {
        (3 * sfb::short(h)[3] as usize, 576)
    } else if short_blocks {
        (sfb::mixed_region1(h), 576)
    } else {
        let long = sfb::long(h);
        let start = |band: usize| long.get(band).map_or(576, |&l| l as usize);
        let r0 = gc.region0_count as usize;
        (start(r0 + 1), start(r0 + gc.region1_count as usize + 2))
    };
    let mut line = 0;
    for (region_end, &t) in [r1.min(big), r2.min(big), big]
        .into_iter()
        .zip(&gc.table_select)
    {
        let root = lut_root(t);
        let lb = linbits(t) as u32;
        while line < region_end {
            let mut r = *br;
            let (x, y) = pair(&mut r, root, lb);
            if r.pos() > end {
                return zero_from(is, line);
            }
            *br = r;
            put(is, line, x);
            put(is, line + 1, y);
            line += 2;
        }
    }
    let root = lut_root(if gc.count1table_select { 33 } else { 32 });
    while line < 576 && br.pos() < end {
        let mut r = *br;
        let q = quad(&mut r, root);
        if r.pos() > end {
            break;
        }
        *br = r;
        for (k, &v) in q.iter().enumerate() {
            put(is, line + k, v);
        }
        line += 4;
    }
    zero_from(is, line.min(576))
}

/// (LUT base, first-level bits) of table `t`; tables without codewords (0, 4, 14) have 0 bits.
fn lut_root(t: u8) -> (u16, u8) {
    LUT_ROOT.get(t as usize).copied().unwrap_or((0, 0))
}

/// One codeword: the leaf value (x << 4 | y, or vwxy for count1).
#[inline(always)]
fn symbol(r: &mut WordReader, (base, first): (u16, u8)) -> u8 {
    let base = base as usize;
    let mut bits = first as u32;
    let mut at = base;
    for _ in 0..LUT_LEVELS {
        let Some(&e) = LUT.get(at + r.peek(bits) as usize) else {
            break;
        };
        if e & LEAF != 0 {
            r.skip(((e >> 8) & 15) as usize);
            return e as u8;
        }
        r.skip(bits as usize);
        bits = ((e >> 12) & 7) as u32 + 1;
        at = base + (e & 0x0FFF) as usize;
    }
    0 // unreachable with the generated LUT
}

/// One big_values pair: codeword, then for x and then y the linbits (if 15) and sign (if not 0).
fn pair(r: &mut WordReader, root: (u16, u8), linbits: u32) -> (i32, i32) {
    if root.1 == 0 {
        return (0, 0);
    }
    let v = symbol(r, root);
    let x = value(r, (v >> 4) as u32, linbits);
    let y = value(r, (v & 15) as u32, linbits);
    (x, y)
}

fn value(r: &mut WordReader, mut v: u32, linbits: u32) -> i32 {
    if v == 15 && linbits != 0 {
        v += r.read(linbits);
    }
    if v != 0 && r.read(1) != 0 {
        -(v as i32)
    } else {
        v as i32
    }
}

/// One count1 quad: codeword, then a sign bit for each non-zero value of v, w, x, y.
fn quad(r: &mut WordReader, root: (u16, u8)) -> [i32; 4] {
    let vwxy = symbol(r, root);
    let mut q = [0; 4];
    for (k, out) in q.iter_mut().enumerate() {
        if vwxy & (8 >> k) != 0 {
            *out = if r.read(1) != 0 { -1 } else { 1 };
        }
    }
    q
}

fn put(is: &mut [i32; 576], line: usize, v: i32) {
    if let Some(slot) = is.get_mut(line) {
        *slot = v;
    }
}

fn zero_from(is: &mut [i32; 576], line: usize) -> usize {
    is.iter_mut().skip(line).for_each(|v| *v = 0);
    line
}
