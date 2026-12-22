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
    let line = decode_no_zero(br, end, gc, h, is);
    zero_from(is, line)
}

/// Like `decode`, but leaves `is[returned..576]` untouched (for callers such as `Decoder` that
/// pass the returned end directly to `requantize`, which never reads past it).
///
/// Not inlined: keeping Huffman out of `decode_channels` gives its hot symbol loop all ARM
/// registers without spilling `base`/`shift` to the stack, and trims `decode_channels`'s frame.
#[inline(never)]
pub(crate) fn decode_no_zero(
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
        if line >= region_end {
            continue;
        }
        let (base, first) = lut_root(t);
        if first == 0 {
            if br.pos() > end {
                return line;
            }
            if let Some(dst) = is.get_mut(line..region_end) {
                dst.fill(0);
            }
            line = region_end;
            continue;
        }
        let lut = LUT.get(base as usize..).unwrap_or(&[]);
        let shift1 = 32 - first as u32;
        let lb = linbits(t) as u32;
        if let Some(dst) = is.get_mut(line..region_end) {
            let (pairs, _) = dst.as_chunks_mut::<2>();
            if lb == 0 {
                for out in pairs {
                    let mut r = *br;
                    let (x, y) = pair_nolb(&mut r, lut, first as u32, shift1);
                    if r.pos() > end {
                        return line;
                    }
                    *br = r;
                    out[0] = x;
                    out[1] = y;
                    line += 2;
                }
            } else {
                for out in pairs {
                    let mut r = *br;
                    let (x, y) = pair_lb(&mut r, lut, first as u32, shift1, lb);
                    if r.pos() > end {
                        return line;
                    }
                    *br = r;
                    out[0] = x;
                    out[1] = y;
                    line += 2;
                }
            }
        }
    }
    let (base, first) = lut_root(if gc.count1table_select { 33 } else { 32 });
    let lut = LUT.get(base as usize..).unwrap_or(&[]);
    let shift1 = 32 - first as u32;
    while line < 576 && br.pos() < end {
        let mut r = *br;
        let q = quad(&mut r, lut, first as u32, shift1);
        if r.pos() > end {
            break;
        }
        *br = r;
        for (k, &v) in q.iter().enumerate() {
            put(is, line + k, v);
        }
        line += 4;
    }
    line.min(576)
}

/// (LUT base, first-level bits) of table `t`; tables without codewords (0, 4, 14) have 0 bits.
fn lut_root(t: u8) -> (u16, u8) {
    LUT_ROOT.get(t as usize).copied().unwrap_or((0, 0))
}

/// One codeword from a pre-loaded 32-bit MSB-aligned window `w` (max codeword length is 19 bits),
/// with level 1 peeled for the ~85-90% single-level hit fast path.
#[inline(always)]
fn symbol_w(w: &mut u32, lut: &[u16], first: u32, shift1: u32) -> (u8, usize) {
    let Some(&e) = lut.get(w.wrapping_shr(shift1) as usize) else {
        return (0, 0);
    };
    if e & LEAF != 0 {
        let len = ((e >> 8) & 15) as u32;
        *w = w.wrapping_shl(len);
        return (e as u8, len as usize);
    }
    symbol_w_deep(w, lut, first, e)
}

/// Level 2+ LUT walk for codewords longer than `first` bits.
#[inline(always)]
fn symbol_w_deep(w: &mut u32, lut: &[u16], first: u32, mut e: u16) -> (u8, usize) {
    *w = w.wrapping_shl(first);
    let mut used = first as usize;
    for _ in 1..LUT_LEVELS {
        let bits = ((e >> 12) & 7) as u32 + 1;
        let at = (e & 0x0FFF) as usize;
        let Some(&next) = lut.get(at + (*w >> (32 - bits)) as usize) else {
            break;
        };
        if next & LEAF != 0 {
            let len = ((next >> 8) & 15) as u32;
            *w = w.wrapping_shl(len);
            return (next as u8, used + len as usize);
        }
        *w = w.wrapping_shl(bits);
        used += bits as usize;
        e = next;
    }
    (0, used) // unreachable with the generated LUT
}

/// One big_values pair for a table with `linbits == 0`: codeword + up to 2 sign bits (<= 21 bits),
/// always served from one 32-bit window load.
#[inline(always)]
fn pair_nolb(r: &mut WordReader, lut: &[u16], first: u32, shift1: u32) -> (i32, i32) {
    let mut w = r.peek32();
    let (v, mut used) = symbol_w(&mut w, lut, first, shift1);
    let x = (v >> 4) as i32;
    let y = (v & 15) as i32;
    let x = if x != 0 {
        let neg = (w as i32) < 0;
        w <<= 1;
        used += 1;
        if neg { -x } else { x }
    } else {
        0
    };
    let y = if y != 0 {
        let neg = (w as i32) < 0;
        used += 1;
        if neg { -y } else { y }
    } else {
        0
    };
    r.skip(used);
    (x, y)
}

/// One big_values pair for a table with `linbits != 0`: loads one 32-bit window for the codeword
/// + signs, only reloading on the `v == 15` escape.
#[inline(always)]
fn pair_lb(
    r: &mut WordReader,
    lut: &[u16],
    first: u32,
    shift1: u32,
    linbits: u32,
) -> (i32, i32) {
    let mut w = r.peek32();
    let (v, mut used) = symbol_w(&mut w, lut, first, shift1);
    let mut x = (v >> 4) as u32;
    let mut y = (v & 15) as u32;
    let x = if x == 15 {
        r.skip(used);
        x += r.read(linbits);
        let neg = r.read(1) != 0;
        w = r.peek32();
        used = 0;
        if neg { -(x as i32) } else { x as i32 }
    } else if x != 0 {
        let neg = (w as i32) < 0;
        w <<= 1;
        used += 1;
        if neg { -(x as i32) } else { x as i32 }
    } else {
        0
    };
    let y = if y == 15 {
        r.skip(used);
        y += r.read(linbits);
        let neg = r.read(1) != 0;
        used = 0;
        if neg { -(y as i32) } else { y as i32 }
    } else if y != 0 {
        let neg = (w as i32) < 0;
        used += 1;
        if neg { -(y as i32) } else { y as i32 }
    } else {
        0
    };
    r.skip(used);
    (x, y)
}

/// One count1 quad: codeword (<= 6 bits) + up to 4 sign bits = <= 10 bits, always served from
/// one 32-bit window load.
#[inline(always)]
fn quad(r: &mut WordReader, lut: &[u16], first: u32, shift1: u32) -> [i32; 4] {
    let mut w = r.peek32();
    let (vwxy, mut used) = symbol_w(&mut w, lut, first, shift1);
    let mut q = [0; 4];
    for (k, out) in q.iter_mut().enumerate() {
        if vwxy & (8 >> k) != 0 {
            *out = if (w as i32) < 0 { -1 } else { 1 };
            w <<= 1;
            used += 1;
        }
    }
    r.skip(used);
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
