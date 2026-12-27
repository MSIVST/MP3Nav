//! Layer III Huffman decoding of the spectral values (ISO/IEC 11172-3 2.4.1.7, 2.4.2.7, Annex B;
//! SPEC 4.2 and 7).
use crate::bits::WordReader;
use crate::header::Header;
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::huffman::{LUT, LUT_LEVELS, LUT_ROOT, linbits};
use crate::tables::sfb;

/// Leaf flag of a `LUT` entry (format: `tables::huffman::LUT`).
const LEAF: u16 = 0x8000;

/// Count1 table A is a flat 64-entry single-level LUT with every entry a leaf, and every table
/// `0..=32` has `first <= 6`, `base + 64 <= LUT.len()`, and `linbits <= 13`.
const COUNT1_A_BASE: usize = LUT_ROOT[32].0 as usize;
const _: () = {
    assert!(LUT_ROOT[32].1 == 6);
    let mut i = 0;
    while i < 64 {
        assert!(LUT[COUNT1_A_BASE + i] & LEAF != 0);
        i += 1;
    }
    let mut t = 0;
    while t <= 32 {
        let (base, first) = LUT_ROOT[t];
        assert!(first <= 6);
        if first > 0 {
            assert!((base as usize) + 64 <= LUT.len());
        }
        t += 1;
    }
};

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

/// `(big, r1, r2)` region bounds for one granule channel (2.4.2.7, R7a).
fn regions(gc: &GranuleChannel, h: &Header) -> (usize, usize, usize) {
    let big = (2 * gc.big_values as usize).min(576);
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
    (big, r1, r2)
}

/// Branchless 32-bit MSB-aligned window load from the first 257 words of the granule buffer.
/// Caller guarantees `(bit >> 5) <= 255` (holds whenever `end <= 8096`, since one symbol advances
/// at most `19 + 14 + 14 = 47` bits before `bit > end` stops decoding).
#[inline(always)]
fn peek32_fast(words: &[i32; 257], bit: usize) -> u32 {
    let i = (bit >> 5) & 255;
    let o = (bit & 31) as u32;
    let a = words[i] as u32;
    let b = words[i + 1] as u32;
    (a << o) | ((b >> 1) >> (31 - o))
}

/// Register bit-cache state passed across the dedicated per-region Huffman loop helpers.
struct FastBits<'a> {
    words: &'a [i32; 257],
    end: usize,
    bit: usize,
    w: u32,
    avail: u32,
}

/// Big-values pair loop for `linbits == 0`. Out of line so `(words, end, bit, w, avail, root,
/// shift1, dst)` stay in ARM registers without spilling to the stack.
#[inline(never)]
fn decode_pairs_nolb(dst: &mut [i32], lut: &[u16], first: u32, fb: &mut FastBits) -> usize {
    let Ok(root) = <&[u16; 64]>::try_from(lut.get(..64).unwrap_or(&[])) else {
        return 0;
    };
    let w257 = fb.words;
    let end = fb.end;
    let mut bit = fb.bit;
    let mut w = fb.w;
    let mut avail = fb.avail;
    let shift1 = 32 - first;
    let (pairs, _) = dst.as_chunks_mut::<2>();
    let mut written = 0usize;
    for out in pairs {
        if avail < 21 {
            w = peek32_fast(w257, bit);
            avail = 32;
        }
        let saved_bit = bit;
        let (v, mut total) = symbol_w_fast(&mut w, root, lut, first, shift1);
        let x = (v >> 4) as i32;
        let y = (v & 15) as i32;
        let x = if x != 0 {
            let neg = (w as i32) < 0;
            w <<= 1;
            total += 1;
            if neg { -x } else { x }
        } else {
            0
        };
        let y = if y != 0 {
            let neg = (w as i32) < 0;
            w <<= 1;
            total += 1;
            if neg { -y } else { y }
        } else {
            0
        };
        bit += total as usize;
        if bit > end {
            fb.bit = saved_bit;
            return written;
        }
        avail -= total;
        out[0] = x;
        out[1] = y;
        written += 2;
    }
    fb.bit = bit;
    fb.w = w;
    fb.avail = avail;
    written
}

/// Big-values pair loop for `linbits > 0` (`first_lb = first | (lb << 8)`).
#[inline(never)]
fn decode_pairs_lb(dst: &mut [i32], lut: &[u16], first_lb: u32, fb: &mut FastBits) -> usize {
    let Ok(root) = <&[u16; 64]>::try_from(lut.get(..64).unwrap_or(&[])) else {
        return 0;
    };
    let first = first_lb & 255;
    let lb = first_lb >> 8;
    let w257 = fb.words;
    let end = fb.end;
    let mut bit = fb.bit;
    let mut w = fb.w;
    let mut avail = fb.avail;
    let shift1 = 32 - first;
    let (pairs, _) = dst.as_chunks_mut::<2>();
    let mut written = 0usize;
    for out in pairs {
        if avail < 21 {
            w = peek32_fast(w257, bit);
            avail = 32;
        }
        let saved_bit = bit;
        let (v, used) = symbol_w_fast(&mut w, root, lut, first, shift1);
        bit += used as usize;
        avail -= used;
        let mut xv = (v >> 4) as u32;
        let mut yv = (v & 15) as u32;
        let x = if xv == 15 {
            if avail < lb + 2 {
                w = peek32_fast(w257, bit);
                avail = 32;
            }
            xv += w.wrapping_shr(32 - lb);
            w = w.wrapping_shl(lb);
            let neg = (w as i32) < 0;
            w <<= 1;
            bit += (lb + 1) as usize;
            avail -= lb + 1;
            if neg { -(xv as i32) } else { xv as i32 }
        } else if xv != 0 {
            let neg = (w as i32) < 0;
            w <<= 1;
            bit += 1;
            avail -= 1;
            if neg { -(xv as i32) } else { xv as i32 }
        } else {
            0
        };
        let y = if yv == 15 {
            if avail < lb + 1 {
                w = peek32_fast(w257, bit);
                avail = 32;
            }
            yv += w.wrapping_shr(32 - lb);
            w = w.wrapping_shl(lb);
            let neg = (w as i32) < 0;
            w <<= 1;
            bit += (lb + 1) as usize;
            avail -= lb + 1;
            if neg { -(yv as i32) } else { yv as i32 }
        } else if yv != 0 {
            let neg = (w as i32) < 0;
            w <<= 1;
            bit += 1;
            avail -= 1;
            if neg { -(yv as i32) } else { yv as i32 }
        } else {
            0
        };
        if bit > end {
            fb.bit = saved_bit;
            return written;
        }
        out[0] = x;
        out[1] = y;
        written += 2;
    }
    fb.bit = bit;
    fb.w = w;
    fb.avail = avail;
    written
}

/// Count1 table A quad loop (`count1table_select == false`).
#[inline(never)]
fn decode_count1_a(dst: &mut [i32], fb: &mut FastBits) -> usize {
    let Ok(lut_a) =
        <&[u16; 64]>::try_from(LUT.get(COUNT1_A_BASE..COUNT1_A_BASE + 64).unwrap_or(&[]))
    else {
        return 0;
    };
    let w257 = fb.words;
    let end = fb.end;
    let mut bit = fb.bit;
    let mut w = fb.w;
    let mut avail = fb.avail;
    let (quads, rem) = dst.as_chunks_mut::<4>();
    let mut written = 0usize;
    for out in quads {
        if bit >= end {
            fb.bit = bit;
            return written;
        }
        if avail < 10 {
            w = peek32_fast(w257, bit);
            avail = 32;
        }
        let saved_bit = bit;
        let e = lut_a[(w >> 26) as usize];
        let len = ((e >> 8) & 15) as u32;
        w = w.wrapping_shl(len);
        let (q, signs) = quad_signs_fast(&mut w, e as u8);
        let total = len + signs;
        bit += total as usize;
        if bit > end {
            fb.bit = saved_bit;
            return written;
        }
        avail -= total;
        *out = q;
        written += 4;
    }
    if !rem.is_empty() && bit < end {
        if avail < 10 {
            w = peek32_fast(w257, bit);
        }
        let saved_bit = bit;
        let e = lut_a[(w >> 26) as usize];
        let len = ((e >> 8) & 15) as u32;
        w = w.wrapping_shl(len);
        let (q, signs) = quad_signs_fast(&mut w, e as u8);
        bit += (len + signs) as usize;
        if bit <= end {
            for (d, &v) in rem.iter_mut().zip(&q) {
                *d = v;
            }
            written += rem.len();
        } else {
            bit = saved_bit;
        }
    }
    fb.bit = bit;
    written
}

/// Count1 table B quad loop (`count1table_select == true`).
#[inline(never)]
fn decode_count1_b(dst: &mut [i32], fb: &mut FastBits) -> usize {
    let w257 = fb.words;
    let end = fb.end;
    let mut bit = fb.bit;
    let mut w = fb.w;
    let mut avail = fb.avail;
    let (quads, rem) = dst.as_chunks_mut::<4>();
    let mut written = 0usize;
    for out in quads {
        if bit >= end {
            fb.bit = bit;
            return written;
        }
        if avail < 8 {
            w = peek32_fast(w257, bit);
            avail = 32;
        }
        let saved_bit = bit;
        let vwxy = (!(w >> 28) & 15) as u8;
        w <<= 4;
        let (q, signs) = quad_signs_fast(&mut w, vwxy);
        let total = 4 + signs;
        bit += total as usize;
        if bit > end {
            fb.bit = saved_bit;
            return written;
        }
        avail -= total;
        *out = q;
        written += 4;
    }
    if !rem.is_empty() && bit < end {
        if avail < 8 {
            w = peek32_fast(w257, bit);
        }
        let saved_bit = bit;
        let vwxy = (!(w >> 28) & 15) as u8;
        w <<= 4;
        let (q, signs) = quad_signs_fast(&mut w, vwxy);
        bit += (4 + signs) as usize;
        if bit <= end {
            for (d, &v) in rem.iter_mut().zip(&q) {
                *d = v;
            }
            written += rem.len();
        } else {
            bit = saved_bit;
        }
    }
    fb.bit = bit;
    written
}

/// Like `decode`, but leaves `is[returned..576]` untouched (for callers such as `Decoder` that
/// pass the returned end directly to `requantize`, which never reads past it).
///
/// Not inlined: keeping Huffman out of `decode_channels` trims `decode_channels`'s frame, and
/// each inner decode loop lives in its own out-of-line function so its bit cache stays in
/// ARM registers without stack spills.
#[inline(never)]
pub(crate) fn decode_no_zero(
    br: &mut WordReader,
    end: usize,
    gc: &GranuleChannel,
    h: &Header,
    is: &mut [i32; 576],
) -> usize {
    let Some(w257) = br.words().first_chunk::<257>() else {
        return decode_no_zero_slow(br, end, gc, h, is);
    };
    let bit = br.pos();
    if bit > end || end > 8096 {
        return decode_no_zero_slow(br, end, gc, h, is);
    }
    let (big, r1, r2) = regions(gc, h);
    let mut fb = FastBits {
        words: w257,
        end,
        bit,
        w: 0,
        avail: 0,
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
            if fb.bit > end {
                br.set_pos(fb.bit);
                return line;
            }
            if let Some(dst) = is.get_mut(line..region_end) {
                dst.fill(0);
            }
            line = region_end;
            continue;
        }
        let lut = LUT.get(base as usize..).unwrap_or(&[]);
        let lb = linbits(t) as u32;
        if let Some(dst) = is.get_mut(line..region_end) {
            let need = dst.len() & !1;
            let got = if lb == 0 {
                decode_pairs_nolb(dst, lut, first as u32, &mut fb)
            } else {
                decode_pairs_lb(dst, lut, first as u32 | (lb << 8), &mut fb)
            };
            line += got;
            if got < need {
                br.set_pos(fb.bit);
                return line;
            }
        }
    }
    if let Some(dst) = is.get_mut(line..576) {
        line += if gc.count1table_select {
            decode_count1_b(dst, &mut fb)
        } else {
            decode_count1_a(dst, &mut fb)
        };
    }
    br.set_pos(fb.bit);
    line.min(576)
}

/// Cold fallback for short word buffers (< 257 words, e.g. unit tests) or extreme bit offsets
/// (`end > 8096`).
#[cold]
#[inline(never)]
#[optimize(size)]
fn decode_no_zero_slow(
    br: &mut WordReader,
    end: usize,
    gc: &GranuleChannel,
    h: &Header,
    is: &mut [i32; 576],
) -> usize {
    let (big, r1, r2) = regions(gc, h);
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
            for out in pairs {
                let mut r = *br;
                let (x, y) = pair_slow(&mut r, lut, first as u32, shift1, lb);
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
    let Some(dst) = is.get_mut(line..576) else {
        return line.min(576);
    };
    let (quads, rem) = dst.as_chunks_mut::<4>();
    let Ok(lut_a) =
        <&[u16; 64]>::try_from(LUT.get(COUNT1_A_BASE..COUNT1_A_BASE + 64).unwrap_or(&[]))
    else {
        return line.min(576);
    };
    for out in quads {
        if br.pos() >= end {
            return line;
        }
        let mut r = *br;
        let q = if gc.count1table_select {
            quad_b_slow(&mut r)
        } else {
            quad_a_slow(&mut r, lut_a)
        };
        if r.pos() > end {
            return line;
        }
        *br = r;
        *out = q;
        line += 4;
    }
    if !rem.is_empty() && br.pos() < end {
        let mut r = *br;
        let q = if gc.count1table_select {
            quad_b_slow(&mut r)
        } else {
            quad_a_slow(&mut r, lut_a)
        };
        if r.pos() <= end {
            *br = r;
            for (d, &v) in rem.iter_mut().zip(&q) {
                *d = v;
            }
            line += rem.len();
        }
    }
    line.min(576)
}

/// (LUT base, first-level bits) of table `t`; tables without codewords (0, 4, 14) have 0 bits.
fn lut_root(t: u8) -> (u16, u8) {
    LUT_ROOT.get(t as usize).copied().unwrap_or((0, 0))
}

/// One codeword from a pre-loaded 32-bit MSB-aligned window `w` using the fixed 64-entry level-1
/// root slice (bounds-check-free on the ~85-90% level-1 hit fast path).
#[inline(always)]
fn symbol_w_fast(
    w: &mut u32,
    root: &[u16; 64],
    lut: &[u16],
    first: u32,
    shift1: u32,
) -> (u8, u32) {
    let e = root[(w.wrapping_shr(shift1) & 63) as usize];
    if e & LEAF != 0 {
        let len = ((e >> 8) & 15) as u32;
        *w = w.wrapping_shl(len);
        return (e as u8, len);
    }
    symbol_w_deep(w, lut, first, e)
}

/// Level 2+ LUT walk for codewords longer than `first` bits.
#[inline(always)]
fn symbol_w_deep(w: &mut u32, lut: &[u16], first: u32, mut e: u16) -> (u8, u32) {
    *w = w.wrapping_shl(first);
    let mut used = first;
    for _ in 1..LUT_LEVELS {
        let bits = ((e >> 12) & 7) as u32 + 1;
        let at = (e & 0x0FFF) as usize;
        let Some(&next) = lut.get(at + (*w >> (32 - bits)) as usize) else {
            break;
        };
        if next & LEAF != 0 {
            let len = ((next >> 8) & 15) as u32;
            *w = w.wrapping_shl(len);
            return (next as u8, used + len);
        }
        *w = w.wrapping_shl(bits);
        used += bits;
        e = next;
    }
    (0, used) // unreachable with the generated LUT
}

/// Decodes up to 4 count1 sign bits from `w` (MSB-aligned right after the codeword), shifting `w`
/// past every consumed sign bit (including `q3`) so the caller's bit cache stays aligned.
#[inline(always)]
fn quad_signs_fast(w: &mut u32, vwxy: u8) -> ([i32; 4], u32) {
    if vwxy == 0 {
        return ([0; 4], 0);
    }
    let mut used = 0u32;
    macro_rules! qbit {
        ($mask:expr) => {
            if vwxy & $mask != 0 {
                let v = if (*w as i32) < 0 { -1 } else { 1 };
                *w <<= 1;
                used += 1;
                v
            } else {
                0
            }
        };
    }
    let q0 = qbit!(8);
    let q1 = qbit!(4);
    let q2 = qbit!(2);
    let q3 = qbit!(1);
    ([q0, q1, q2, q3], used)
}

#[optimize(size)]
fn pair_slow(r: &mut WordReader, lut: &[u16], first: u32, shift1: u32, linbits: u32) -> (i32, i32) {
    let mut w = r.peek32();
    let Some(&e) = lut.get(w.wrapping_shr(shift1) as usize) else {
        return (0, 0);
    };
    let (v, used) = if e & LEAF != 0 {
        let len = ((e >> 8) & 15) as u32;
        w = w.wrapping_shl(len);
        (e as u8, len)
    } else {
        symbol_w_deep(&mut w, lut, first, e)
    };
    let mut used = used as usize;
    let mut x = (v >> 4) as u32;
    let mut y = (v & 15) as u32;
    let x = if x == 15 && linbits != 0 {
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
    let y = if y == 15 && linbits != 0 {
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

#[optimize(size)]
fn quad_a_slow(r: &mut WordReader, lut: &[u16; 64]) -> [i32; 4] {
    let mut w = r.peek32();
    let e = lut[(w >> 26) as usize];
    let len = ((e >> 8) & 15) as u32;
    w = w.wrapping_shl(len);
    let (q, signs) = quad_signs_fast(&mut w, e as u8);
    r.skip((len + signs) as usize);
    q
}

#[optimize(size)]
fn quad_b_slow(r: &mut WordReader) -> [i32; 4] {
    let mut w = r.peek32();
    let vwxy = (!(w >> 28) & 15) as u8;
    w <<= 4;
    let (q, signs) = quad_signs_fast(&mut w, vwxy);
    r.skip((4 + signs) as usize);
    q
}

fn zero_from(is: &mut [i32; 576], line: usize) -> usize {
    is.iter_mut().skip(line).for_each(|v| *v = 0);
    line
}
