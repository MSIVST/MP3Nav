//! Layer III requantisation (ISO/IEC 11172-3 2.4.3.4.7; SPEC 4.2): Huffman values `is` to Q26
//! spectral values `xr`.
//!
//! xr = sign(is) |is|^(4/3) 2^(e4/4), with the exponent e4 in quarter powers of two:
//! - long band:  e4 = global_gain - 210 - 4m (scalefac_l + preflag pretab)
//! - short band, window w: e4 = global_gain - 210 - 8 subblock_gain[w] - 4m scalefac_s[w]
//!
//! where 4m = 2 (`scalefac_scale` = 0) or 4. |is|^(4/3) = M 2^(E - 31) with an integer mantissa
//! M in [2^31, 2^32) (`mant43`, `exp43`), and 2^(e4/4) = 2^(e4 >> 2) F with F = 2^((e4 & 3)/4)
//! in Q31. The 64-bit product M F is shifted to Q26, rounded to nearest (halves away from zero)
//! and clamped to the i32 range.
use crate::header::Header;
use crate::l3::scalefactors::{PRETAB, Scalefactors};
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::sfb;

/// Largest |is| the Huffman syntax produces (15 + 2^13 - 1, SPEC 4.2); larger magnitudes are
/// treated as this one.
const MAX_IS: u32 = 8206;

/// |is| below this take their mantissa from `POW43`; the rest compute it.
const TABLE_LEN: usize = 256;

/// 2^(r/4) in Q31 for r = 0..3, rounded to nearest (exact integer computation, PROVENANCE.md).
const POW2_QUARTER: [u32; 4] = [2_147_483_648, 2_553_802_834, 3_037_000_500, 3_611_622_603];

/// `mant43(n)` for 1 <= n < TABLE_LEN (entry 0 unused), 1 KiB at TABLE_LEN 256 (plan 5 size
/// tradeoff, measured). The compiler evaluates the initializer; the array is never built on
/// a run-time stack.
static POW43: [u32; TABLE_LEN] = {
    let mut t = [0; TABLE_LEN];
    let mut n = 1;
    while n < TABLE_LEN {
        t[n] = mant43(n as u32);
        n += 1;
    }
    t
};

/// `exp43(n)` for 1 <= n < TABLE_LEN (entry 0 unused), 256 B at TABLE_LEN 256; `line` reads
/// it instead of recomputing two squarings and a division of 3 per non-zero line (plan 5).
static EXP43: [u8; TABLE_LEN] = {
    let mut t = [0; TABLE_LEN];
    let mut n = 1;
    while n < TABLE_LEN {
        t[n] = exp43(n as u32) as u8;
        n += 1;
    }
    t
};

/// floor(log2 n^(4/3)) = floor(floor(log2 n^4) / 3), for 1 <= n <= MAX_IS (n^4 < 2^53).
const fn exp43(n: u32) -> u32 {
    let n2 = n as u64 * n as u64;
    (63 - (n2 * n2).leading_zeros()) / 3
}

/// Mantissa M of n^(4/3) = M 2^(exp43(n) - 31), truncated, for 1 <= n <= MAX_IS: the integer
/// cube root of n^4 2^(3 (31 - E)), which lies in [2^93, 2^96), found bit by bit.
const fn mant43(n: u32) -> u32 {
    mant43_e(n, exp43(n))
}

/// `mant43` with `exp43(n)` already computed (plan 5: `line` must not compute it twice).
const fn mant43_e(n: u32, e: u32) -> u32 {
    let n2 = n as u64 * n as u64;
    let cube = ((n2 * n2) as u128) << (3 * (31 - e));
    let mut m: u64 = 1 << 31;
    let mut bit: u64 = 1 << 30;
    while bit != 0 {
        let c = m | bit;
        if (c * c) as u128 * c as u128 <= cube {
            m = c;
        }
        bit >>= 1;
    }
    m as u32
}

/// `2^(r/3)` in Q31 for r = 0..3.
const CBRT2_Q31: [u32; 3] = [1 << 31, mant43(2), mant43(4)];

/// Fast `(mant43(n), exp43(n))` for `TABLE_LEN <= n <= MAX_IS`, within 7 ULPs of `mant43(n)`
/// (over 28 bits of precision) using 3-step Newton-Raphson inverse cube root in `u64` (no `u128`,
/// no divisions).
#[optimize(size)]
fn mant43_fast(n: u32) -> (u32, u32) {
    const INV3: u64 = 0x5555_5556; // round(2^32 / 3)
    const INIT_C0: u32 = 2_561_947_992; // round(1.193 * 2^31)
    const INIT_C1: u64 = 884_763_263; // round(0.206 * 2^32)

    let b = 31 - n.leading_zeros();
    let x = (n << (31 - b)) as u64; // Q31 in [1, 2)
    let mut y = (INIT_C0 - ((x * INIT_C1) >> 32) as u32) as u64; // Q31
    for _ in 0..3 {
        let y2 = (y * y) >> 31;
        let y3 = (y2 * y) >> 31;
        let xy3 = (x * y3) >> 31;
        let f = (((4u64 << 31) - xy3) * INV3) >> 32;
        y = (y * f) >> 31;
    }
    let x2 = (x * x) >> 31;
    let y2 = (y * y) >> 31;
    let p = (x2 * y2) >> 31;
    let mut q = (4 * b) / 3;
    let r = ((4 * b) % 3) as usize;
    let mut m = (p * CBRT2_Q31[r.min(2)] as u64) >> 31;
    while m >= (1u64 << 32) {
        m >>= 1;
        q += 1;
    }
    (m as u32, q)
}

/// `line_any` for the values and exponents nearly every line has, else `line_any` itself. With
/// the shift s of `line_any` at 34 or more, its product matters only from bit 33 up, so the high
/// word is enough, and the result is below 2^31: the same value without a 64-bit shift or clamp.
/// `k_base = 3 - (e4 >> 2)`, `q = POW2_QUARTER[(e4 & 3) as usize] as u64`, and `one` is the
/// band's precomputed `|v| == 1` value (all hoisted per band).
#[inline(always)]
fn line_band(v: i32, e4: i32, k_base: i32, q: u64, one: i32) -> i32 {
    if v == 0 {
        return 0;
    }
    if k_base >= 1 {
        if v == 1 {
            return one;
        }
        if v == -1 {
            return -one;
        }
    }
    let n = v.unsigned_abs() as usize;
    if n < TABLE_LEN {
        let k = k_base - EXP43[n] as i32; // s - 33
        if k >= 32 {
            return 0;
        }
        if k >= 1 {
            let hi = (POW43[n] as u64 * q) >> 32;
            let mag = (((hi as u32 >> k) + 1) >> 1) as i32;
            return if v < 0 { -mag } else { mag };
        }
    }
    line_any(v, e4)
}

/// Q26 value of sign(v) |v|^(4/3) 2^(e4/4), rounded to nearest with halves away from zero, and
/// clamped to i32: an overload gives i32::MAX, or i32::MIN when negative.
#[cold]
#[inline(never)]
#[optimize(size)]
fn line_any(v: i32, e4: i32) -> i32 {
    let n = v.unsigned_abs().min(MAX_IS);
    if n == 0 {
        return 0;
    }
    let (m, e) = if (n as usize) < TABLE_LEN {
        (POW43[n as usize], EXP43[n as usize] as u32)
    } else {
        mant43_fast(n)
    };
    // xr 2^26 = M 2^(E - 31) F 2^(e4 >> 2) 2^(-31) 2^26 = M F / 2^s, with M F in [2^62, 2^64).
    let p = m as u64 * POW2_QUARTER[(e4 & 3) as usize] as u64;
    let s = 36 - (e4 >> 2) - e as i32;
    let mag = if s < 32 {
        1 << 31 // at least 2^62 / 2^31: out of range either way
    } else if s > 64 {
        0 // below 2^64 / 2^65 = 1/2
    } else {
        ((p >> (s - 1)) + 1) >> 1
    };
    // mag <= 2^31: negated it is at least i32::MIN (2^31 as i32 is i32::MIN, its own negation),
    // and positive it clamps to i32::MAX. In 32 bits, the same as an i64 clamp.
    let mag = mag.min(1 << 31) as u32;
    if v < 0 {
        (mag as i32).wrapping_neg()
    } else {
        mag.min(i32::MAX as u32) as i32
    }
}

/// e4 of long band `b`.
fn long_e4(gc: &GranuleChannel, sf: &Scalefactors, b: usize) -> i32 {
    let pre = if sf.preflag {
        PRETAB.get(b).copied().unwrap_or(0)
    } else {
        0
    };
    let scf = sf.l.get(b).copied().unwrap_or(0) as i32 + pre as i32;
    gc.global_gain as i32 - 210 - (scf << (1 + gc.scalefac_scale as u32))
}

/// e4 of short band `b`, window `w`. Band 12 has no scalefactor (it stays 0); `b` past 12, which
/// only the empty padding bands of `sfb::mixed` reach, uses 0.
fn short_e4(gc: &GranuleChannel, sf: &Scalefactors, b: usize, w: usize) -> i32 {
    let scf = sf.s.get(b).and_then(|s| s.get(w)).copied().unwrap_or(0) as i32;
    let sbg = gc.subblock_gain.get(w).copied().unwrap_or(0) as i32;
    gc.global_gain as i32 - 210 - 8 * sbg - (scf << (1 + gc.scalefac_scale as u32))
}

/// Requantises one scalefactor band `lo..hi` (`hi <= end`) with quarter-step exponent `e4`.
/// Out of line so long, short, and mixed band loops share one copy and give the inner `11..=31`
/// loop all ARM registers without spills.
#[inline(never)]
fn put_band(
    is: &[i32; 576],
    xr: &mut [i32; 576],
    lo: usize,
    hi: usize,
    big: usize,
    e4: i32,
) {
    let (Some(x_slice), Some(v_slice)) = (xr.get_mut(lo..hi), is.get(lo..hi)) else {
        return;
    };
    let k_base = 3 - (e4 >> 2);
    let q = POW2_QUARTER[(e4 & 3) as usize] as u64;
    if lo >= big && k_base >= 1 {
        let one = if k_base < 32 {
            ((((q >> 1) as u32 >> k_base) + 1) >> 1) as i32
        } else {
            0
        };
        let neg_one = -one;
        let (x4, x_rem) = x_slice.as_chunks_mut::<4>();
        let (v4, v_rem) = v_slice.as_chunks::<4>();
        for (xs, vs) in x4.iter_mut().zip(v4) {
            macro_rules! c1 {
                ($i:expr) => {{
                    let v = vs[$i];
                    xs[$i] = if v > 0 {
                        one
                    } else if v < 0 {
                        neg_one
                    } else {
                        0
                    };
                }};
            }
            c1!(0);
            c1!(1);
            c1!(2);
            c1!(3);
        }
        for (x, &v) in x_rem.iter_mut().zip(v_rem) {
            *x = if v > 0 {
                one
            } else if v < 0 {
                neg_one
            } else {
                0
            };
        }
        return;
    }
    // For `n < TABLE_LEN` (256), `EXP43[n]` lies in `0..=10`. So when `11 <= k_base <= 31`,
    // `k = k_base - EXP43[n]` is guaranteed to lie in `1..=31` for every table entry: no
    // per-line `k` range checks needed.
    if (11..=31).contains(&k_base) {
        let one = ((((q >> 1) as u32 >> k_base) + 1) >> 1) as i32;
        let neg_one = -one;
        for (x, &v) in x_slice.iter_mut().zip(v_slice) {
            *x = if v == 0 {
                0
            } else {
                let n = v.unsigned_abs() as usize;
                if n == 1 {
                    if v < 0 { neg_one } else { one }
                } else if n < TABLE_LEN {
                    let k = (k_base - EXP43[n] as i32) as u32;
                    let hi = (POW43[n] as u64 * q) >> 32;
                    let mag = (((hi as u32).wrapping_shr(k) + 1) >> 1) as i32;
                    if v < 0 { -mag } else { mag }
                } else {
                    line_any(v, e4)
                }
            };
        }
    } else {
        let one = if (1..32).contains(&k_base) {
            ((((q >> 1) as u32 >> k_base) + 1) >> 1) as i32
        } else {
            0
        };
        for (x, &v) in x_slice.iter_mut().zip(v_slice) {
            *x = line_band(v, e4, k_base, q, one);
        }
    }
}

fn requantize_inner(
    is: &[i32; 576],
    end: usize,
    big: usize,
    gc: &GranuleChannel,
    sf: &Scalefactors,
    h: &Header,
    xr: &mut [i32; 576],
) {
    if !(gc.window_switching && gc.block_type == 2) {
        let starts = sfb::long(h);
        for (b, (&lo, &hi)) in starts.iter().zip(&starts[1..]).enumerate() {
            let lo = lo as usize;
            if lo >= end {
                break;
            }
            put_band(is, xr, lo, (hi as usize).min(end), big, long_e4(gc, sf, b));
        }
    } else if !gc.mixed_block {
        let starts = sfb::short(h);
        for (b, (&lo, &hi)) in starts.iter().zip(&starts[1..]).enumerate() {
            if 3 * lo as usize >= end {
                break;
            }
            let width = hi - lo;
            for w in 0..3 {
                let first = (3 * lo + w * width) as usize;
                if first >= end {
                    continue;
                }
                put_band(
                    is,
                    xr,
                    first,
                    (first + width as usize).min(end),
                    big,
                    short_e4(gc, sf, b, w as usize),
                );
            }
        }
    } else {
        let starts = sfb::mixed(h);
        let n_long = sfb::mixed_long_bands(h);
        for (b, (&lo, &hi)) in starts.iter().zip(&starts[1..]).enumerate() {
            let lo = lo as usize;
            if lo >= end {
                break;
            }
            let e4 = match b.checked_sub(n_long) {
                None => long_e4(gc, sf, b),
                Some(k) => short_e4(gc, sf, 3 + k / 3, k % 3),
            };
            put_band(is, xr, lo, (hi as usize).min(end), big, e4);
        }
    }
}

/// Requantises the first `end` lines of one granule and channel (`end` from Huffman decoding,
/// clamped to 576) into `xr`; lines from `end` on are 0. The band layout follows the block:
/// long (`sfb::long`), short (`sfb::short`, lines by band, then window, then frequency) or mixed
/// (`sfb::mixed`). Pre-emphasis comes from `sf.preflag`, which both scalefactor readers set.
pub fn requantize(
    is: &[i32; 576],
    end: usize,
    gc: &GranuleChannel,
    sf: &Scalefactors,
    h: &Header,
    xr: &mut [i32; 576],
) {
    let end = end.min(576);
    requantize_inner(is, end, 576, gc, sf, h, xr);
    if let Some(tail) = xr.get_mut(end..) {
        tail.fill(0);
    }
}

/// Like `requantize`, for `Decoder`: lines from `2 * gc.big_values` up to `end` came from
/// count1 decoding (values in `-1..=1`), and lines from `end` on are left for the caller to
/// zero only up to the active stereo/hybrid limit.
pub(crate) fn requantize_from_huffman(
    is: &[i32; 576],
    end: usize,
    gc: &GranuleChannel,
    sf: &Scalefactors,
    h: &Header,
    xr: &mut [i32; 576],
) {
    let end = end.min(576);
    let big = (2 * gc.big_values as usize).min(end);
    requantize_inner(is, end, big, gc, sf, h, xr);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `line_band`'s high-word shortcut gives `line_any`'s value for every table entry, its
    /// neighbours past the table, both signs and every exponent the syntax can produce:
    /// e4 = global_gain - 210 - 8 subblock_gain - 4m (scalefac + pretab), -210 - 56 - 72..=45.
    #[test]
    fn line_matches_line_any() {
        for e4 in -400..=60 {
            let k_base = 3 - (e4 >> 2);
            let q = POW2_QUARTER[(e4 & 3) as usize] as u64;
            let one = line_any(1, e4);
            for n in 0..TABLE_LEN as i32 + 8 {
                for v in [n, -n] {
                    assert_eq!(
                        line_band(v, e4, k_base, q, one),
                        line_any(v, e4),
                        "v {v} e4 {e4}"
                    );
                }
            }
        }
    }

    /// `mant43_fast` matches exact `mant43` in exponent and within 8 ULPs of mantissa across
    /// every possible Huffman magnitude past `TABLE_LEN`.
    #[test]
    fn mant43_fast_matches_exact() {
        for n in TABLE_LEN as u32..=MAX_IS {
            let e_ref = exp43(n);
            let m_ref = mant43_e(n, e_ref);
            let (m_fast, e_fast) = mant43_fast(n);
            assert_eq!(e_fast, e_ref, "n {n}");
            assert!(
                m_fast.abs_diff(m_ref) <= 8,
                "n {n}: fast {m_fast}, ref {m_ref}"
            );
        }
    }
}
