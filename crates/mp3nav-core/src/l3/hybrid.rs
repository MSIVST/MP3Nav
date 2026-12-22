//! Layer III hybrid filter bank (ISO/IEC 11172-3 2.4.3.4.10, Annex A; SPEC 4.2): one channel's
//! requantised, stereo-processed Q26 lines to the 18 x 32 subband samples of the synthesis.
//!
//! - **Alias reduction:** butterflies across the subband boundaries of the long part (every
//!   boundary of a long block; in a mixed block only those inside its 2 long subbands, or 4 at
//!   MPEG-2.5 8 kHz, ruling R18), in place on `xr`, with `CS`/`CA` (Q31).
//! - **Reorder:** short band b, window w, line k (line 3 s[b] + w width + k) is frequency
//!   s[b] + k of window w. Subband sb's window w takes frequencies 6 sb..6 sb + 5; they are read
//!   from their lines when the subband's IMDCT input is gathered, so no reordered copy is made.
//!   The long part of a mixed block is not reordered.
//! - **IMDCT** (n = 36 long, 3 x 12 short) through the DCT-IV of N = n/2 points,
//!   y_j = sum_k X_k cos(pi/N (j + 1/2)(k + 1/2)), which extends as y_(2N-1-j) = -y_j and
//!   y_(j+2N) = -y_j. Then x_i = y_(i + N/2): x_r = y_(N/2+r), x_(N-1-r) = -y_(N/2+r),
//!   x_(N+r) = x_(2N-1-r) = -y_(N/2-1-r) for r < N/2.
//! - **DCT-IV** through an N/2-point complex DFT. With a_n = X_(2n), b_n = X_(N-1-2n):
//!   Z_m = e^(-i pi (m + 1/4)/N) sum_n (a_n + i b_n) e^(-i pi n/N) e^(-2 pi i nm/(N/2)),
//!   y_(2m) = Re Z_m, y_(N-1-2m) = -Im Z_m. The 9-point DFT is 3 x 3 (n = 3 n1 + n2,
//!   m = m1 + 3 m2): 3-point DFTs over n1, twiddles W9^(n2 m1), 3-point DFTs over n2.
//! - **Window, overlap:** the window of the block type (the long part of a mixed block takes the
//!   normal one), the first 18 values added to `overlap`, the last 18 kept there.
//! - **Frequency inversion:** odd time slots of odd subbands are negated.
//!
//! Precision: a subband whose IMDCT inputs all have |x| < 2^26 runs in i32 (Q27 values, Q31
//! constants, `mulh` products). The bit below Q26 halves what those truncated products add to
//! the error, and the window's product takes it off again without a shift. No intermediate can
//! overflow: each is a linear form of the inputs with an L1 norm of at most 11.76 (IMDCT-36) or
//! 3.92 (IMDCT-12), and 11.76 x 2^27 < 2^31. Any other subband runs in i64 (Q34 values, Q62 constants, i128
//! products). Every stored value saturates (alias-reduced lines, outputs, overlap).
use core::ops::{Add, Neg, Sub};

use crate::fixed::mulh;
use crate::header::Header;
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::imdct::{
    CA, CS, NORMAL, POST6, PRE6, ROT31, ROT62, SHORT, SQRT3_2_31, SQRT3_2_62, START, STOP, WIN31,
    WIN62,
};
use crate::tables::sfb;

/// A subband whose IMDCT inputs all lie below this magnitude (1.0) takes the i32 path.
const FAST_LIMIT: u32 = 1 << 26;

/// Fraction bits the i64 path adds to Q26.
const WIDE_FRAC: u32 = 8;

/// Arithmetic of one IMDCT path. `i32`: Q27 values, Q31 constants, products by `mulh`. `i64`: Q34
/// values, Q62 constants, i128 products rounded to nearest, halves up.
/// Every `r`, `w` and `i` passed lies inside its table. The implementations clamp them anyway:
/// that changes nothing, but lets the compiler prove the indexing in range where they are not
/// inlined (no panic path at any optimisation level, SPEC 3).
trait Lane: Copy + Add<Output = Self> + Sub<Output = Self> + Neg<Output = Self> {
    type Rot: Copy + 'static;
    type Scalar: Copy + 'static;
    const ZERO: Self;
    /// The lane's rotation table (`ROT31`/`ROT62`); callers slice the ranges they use, so no
    /// per-rotation index clamp is needed (plan 5).
    const ROTS: &'static [Self::Rot];
    /// 9-point DCT-II cosine constants: cos(pi/9), cos(2pi/9), cos(pi/18), cos(5pi/18).
    const C1: Self::Scalar;
    const C2: Self::Scalar;
    const S1: Self::Scalar;
    const S5: Self::Scalar;
    fn load(x: i32) -> Self;
    /// self / 2, rounded down.
    fn half(self) -> Self;
    /// self sqrt(3)/2.
    fn sqrt3_2(self) -> Self;
    /// (a + ib) e^(-it) for rotation `(cos t, sin t)` from `ROTS`.
    fn rot(a: Self, b: Self, e: Self::Rot) -> (Self, Self);
    /// Pre-rotation `[cos(pi(2k+1)/72), sin(pi(2k+1)/72)]` for `k < 9` (reuses `WIN[NORMAL]`).
    fn pre18(k: usize) -> Self::Rot;
    /// `a * c1 + b * c2` (Q31/Q62).
    fn mul_add(a: Self, c1: Self::Scalar, b: Self, c2: Self::Scalar) -> Self;
    /// self times value `i` of window `w`, in Q26, not clamped.
    fn win(self, w: usize, i: usize) -> i64;
    /// sat(ov + v) and sat(ov - v) of an overlap value and a `win` product.
    fn add_sat(ov: i32, v: i64) -> i32;
    fn sub_sat(ov: i32, v: i64) -> i32;
    /// sat(v) of a `win` product.
    fn narrow(v: i64) -> i32;
}

/// `WIN31` as i32, the i32 lane's window: 1.0 (2^31) becomes 1 - 2^-31.
static WIN31_I32: [[i32; 36]; 4] = {
    let mut t = [[0; 36]; 4];
    let mut w = 0;
    while w < 4 {
        let mut i = 0;
        while i < 36 {
            assert!(WIN31[w][i] <= 1 << 31);
            t[w][i] = if WIN31[w][i] == 1 << 31 {
                i32::MAX
            } else {
                WIN31[w][i] as i32
            };
            i += 1;
        }
        w += 1;
    }
    t
};

impl Lane for i32 {
    type Rot = [i32; 2];
    type Scalar = i32;
    const ROTS: &'static [Self::Rot] = &ROT31;
    const ZERO: i32 = 0;
    const C1: i32 = 2_017_974_537; // cos(pi/9), Q31
    const C2: i32 = 1_645_067_915; // cos(2pi/9), Q31
    const S1: i32 = 2_114_858_546; // cos(pi/18), Q31
    const S5: i32 = 1_380_375_881; // cos(5pi/18), Q31
    fn load(x: i32) -> i32 {
        x << 1
    }
    fn half(self) -> i32 {
        self >> 1
    }
    fn sqrt3_2(self) -> i32 {
        2 * mulh(self, SQRT3_2_31)
    }
    fn rot(a: i32, b: i32, [c, s]: [i32; 2]) -> (i32, i32) {
        (2 * (mulh(a, c) + mulh(b, s)), 2 * (mulh(b, c) - mulh(a, s)))
    }
    fn pre18(k: usize) -> [i32; 2] {
        let k = k.min(8);
        [WIN31_I32[NORMAL][17 - k], WIN31_I32[NORMAL][k]]
    }
    fn mul_add(a: i32, c1: i32, b: i32, c2: i32) -> i32 {
        2 * (mulh(a, c1) + mulh(b, c2))
    }
    /// Q27 x Q31 / 2^32 is Q26: no doubling.
    fn win(self, w: usize, i: usize) -> i64 {
        mulh(self, WIN31_I32[w.min(SHORT)][i.min(35)]) as i64
    }
    // `v` is a `win` product, an exact i32 here: these saturate
    // only the 32-bit sum (one qadd/qsub on ARMv6), and narrowing is exact.
    fn add_sat(ov: i32, v: i64) -> i32 {
        ov.saturating_add(v as i32)
    }
    fn sub_sat(ov: i32, v: i64) -> i32 {
        ov.saturating_sub(v as i32)
    }
    fn narrow(v: i64) -> i32 {
        v as i32
    }
}

impl Lane for i64 {
    type Rot = [i64; 2];
    type Scalar = i64;
    const ROTS: &'static [Self::Rot] = &ROT62;
    const ZERO: i64 = 0;
    const C1: i64 = 4_333_567_320_897_763_126; // cos(pi/9), Q62
    const C2: i64 = 3_532_756_447_825_785_444; // cos(2pi/9), Q62
    const S1: i64 = 4_541_624_145_405_292_212; // cos(pi/18), Q62
    const S5: i64 = 2_964_334_632_409_774_423; // cos(5pi/18), Q62
    fn load(x: i32) -> i64 {
        (x as i64) << WIDE_FRAC
    }
    fn half(self) -> i64 {
        self >> 1
    }
    fn sqrt3_2(self) -> i64 {
        ((self as i128 * SQRT3_2_62 as i128 + (1 << 61)) >> 62) as i64
    }
    fn rot(a: i64, b: i64, [c, s]: [i64; 2]) -> (i64, i64) {
        let (a, b, c, s) = (a as i128, b as i128, c as i128, s as i128);
        (
            ((a * c + b * s + (1 << 61)) >> 62) as i64,
            ((b * c - a * s + (1 << 61)) >> 62) as i64,
        )
    }
    fn pre18(k: usize) -> [i64; 2] {
        let k = k.min(8);
        [WIN62[NORMAL][17 - k] as i64, WIN62[NORMAL][k] as i64]
    }
    fn mul_add(a: i64, c1: i64, b: i64, c2: i64) -> i64 {
        ((a as i128 * c1 as i128 + b as i128 * c2 as i128 + (1 << 61)) >> 62) as i64
    }
    fn win(self, w: usize, i: usize) -> i64 {
        const S: u32 = 62 + WIDE_FRAC;
        ((self as i128 * WIN62[w.min(SHORT)][i.min(35)] as i128 + (1 << (S - 1))) >> S) as i64
    }
    fn add_sat(ov: i32, v: i64) -> i32 {
        sat(ov as i64 + v)
    }
    fn sub_sat(ov: i32, v: i64) -> i32 {
        sat(ov as i64 - v)
    }
    fn narrow(v: i64) -> i32 {
        sat(v)
    }
}

/// A complex value (re, im).
type Cx<L> = (L, L);

/// 3-point DFT X_m = sum_n x_n e^(-2 pi i nm/3).
fn dft3<L: Lane>(a: Cx<L>, b: Cx<L>, c: Cx<L>) -> [Cx<L>; 3] {
    let (sr, si) = (b.0 + c.0, b.1 + c.1);
    let (dr, di) = (b.0 - c.0, b.1 - c.1);
    let (tr, ti) = (a.0 - sr.half(), a.1 - si.half());
    let (er, ei) = (di.sqrt3_2(), dr.sqrt3_2());
    [(a.0 + sr, a.1 + si), (tr + er, ti - ei), (tr - er, ti + ei)]
}

/// 9-point DCT-II: `C[m] = sum_{k=0}^8 u[k] cos(pi * m * (2k + 1) / 18)`, 14 multiplies.
fn dct2_9<L: Lane>(u: &[L; 9]) -> [L; 9] {
    let s0 = u[0] + u[8];
    let s1 = u[1] + u[7];
    let s2 = u[2] + u[6];
    let s3 = u[3] + u[5];
    let s4 = u[4];
    let c0 = s0 + s1 + s2 + s3 + s4;
    let c6 = (s0 + s2 + s3).half() - (s1 + s4);
    let t = s1.half() - s4;
    let c2 = L::mul_add(s0 - s2, L::C1, s2 - s3, L::C2) + t;
    let c4 = L::mul_add(s3 - s2, L::C1, s0 - s3, L::C2) - t;
    let c8 = L::mul_add(s0 - s3, L::C1, s2 - s0, L::C2) - t;

    let d0 = u[0] - u[8];
    let d1 = u[1] - u[7];
    let d2 = u[2] - u[6];
    let d3 = u[3] - u[5];
    let c3 = (d0 - d2 - d3).sqrt3_2();
    let p1 = d1.sqrt3_2();
    let c1 = L::mul_add(d0 + d3, L::S1, d2 - d3, L::S5) + p1;
    let c5 = L::mul_add(d3 - d2, L::S1, d0 + d2, L::S5) - p1;
    let c7 = L::mul_add(d0 + d2, L::S1, -(d0 + d3), L::S5) - p1;
    [c0, c1, c2, c3, c4, c5, c6, c7, c8]
}

/// 18-point DCT-IV via 9 pre-rotations and two 9-point DCT-IIs (64 multiplies vs 96 for the
/// 9-point complex DFT, worst-case intermediate L1 norm 11.76 < 16).
fn dct4_18<L: Lane>(x: &[i32; 18]) -> [L; 18] {
    let (mut u, mut v) = ([L::ZERO; 9], [L::ZERO; 9]);
    for k in 0..9 {
        let (a, b) = (L::load(x[k]), L::load(x[17 - k]));
        let (uk, vk) = L::rot(a, b, L::pre18(k));
        u[k] = uk;
        v[k] = if k & 1 == 0 { vk } else { -vk };
    }
    let c = dct2_9(&u);
    let s = dct2_9(&v);
    let mut y = [L::ZERO; 18];
    y[0] = c[0];
    y[17] = -s[0];
    for m in 1..9 {
        let sm = s[9 - m];
        y[2 * m] = c[m] + sm;
        y[2 * m - 1] = c[m] - sm;
    }
    y
}

/// 6-point DCT-IV through a 3-point complex DFT (module docs).
fn dct4_6<L: Lane>(x: &[i32; 6]) -> [L; 6] {
    let v0 = (L::load(x[0]), L::load(x[5]));
    let v1 = L::rot(L::load(x[2]), L::load(x[3]), L::ROTS[PRE6]);
    let v2 = L::rot(L::load(x[4]), L::load(x[1]), L::ROTS[PRE6 + 1]);
    let mut y = [L::ZERO; 6];
    for (m, (re, im)) in dft3(v0, v1, v2).into_iter().enumerate() {
        let (zr, zi) = L::rot(re, im, L::ROTS[POST6 + m]);
        y[2 * m] = zr;
        y[5 - 2 * m] = -zi;
    }
    y
}

/// The 12-point IMDCT of one short window, windowed, in Q26.
fn imdct12<L: Lane>(x: &[i32; 6]) -> [i64; 12] {
    let y = dct4_6::<L>(x);
    let mut z = [0; 12];
    for r in 0..3 {
        let (p, q) = (y[3 + r], -y[2 - r]);
        z[r] = p.win(SHORT, r);
        z[5 - r] = -p.win(SHORT, 5 - r);
        z[6 + r] = q.win(SHORT, 6 + r);
        z[11 - r] = q.win(SHORT, 11 - r);
    }
    z
}

fn sat(v: i64) -> i32 {
    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// out[t][sb] = v, with the frequency inversion of odd t in odd sb. sb < 32 and t < 18 always;
/// `get_mut` keeps the stage free of panics.
fn put(out: &mut [[i32; 32]; 18], sb: usize, t: usize, v: i32) {
    if let Some(o) = out.get_mut(t).and_then(|row| row.get_mut(sb)) {
        *o = if sb & t & 1 == 1 {
            v.saturating_neg()
        } else {
            v
        };
    }
}

/// A long subband: 36-point IMDCT of `x`, window `w`, overlap-add.
///
/// Not inlined (nor `short_subband`): inlined, the i32 and i64 variants put their register
/// spills into one frame of the caller, and the decoder's peak stack on ARM1176 grew past
/// SPEC T7's 2,048 bytes (2,132; 1,532 out of line, with 3% fewer instructions).
#[inline(never)]
fn long_subband<L: Lane>(
    x: &[i32; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    let y = dct4_18::<L>(x);
    if sb & 1 == 0 {
        long_out::<L, false>(&y, w, ov, out, sb);
    } else {
        long_out::<L, true>(&y, w, ov, out, sb);
    }
}

#[inline(always)]
fn long_out_step<L: Lane, const NEG_A: bool, const NEG_B: bool>(
    y: &[L; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
    r: usize,
) {
    let (sb, r) = (sb & 31, r.min(8));
    let (p, q) = (y[9 + r], -y[8 - r]);
    let a = L::add_sat(ov[r], p.win(w, r));
    let b = L::sub_sat(ov[17 - r], p.win(w, 17 - r));
    out[r][sb] = if NEG_A { a.saturating_neg() } else { a };
    out[17 - r][sb] = if NEG_B { b.saturating_neg() } else { b };
    ov[r] = L::narrow(q.win(w, 18 + r));
    ov[17 - r] = L::narrow(q.win(w, 35 - r));
}

/// `long_subband`'s window, overlap-add and frequency inversion, which only an ODD subband has.
#[inline(always)]
fn long_out<L: Lane, const ODD: bool>(
    y: &[L; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    if !ODD {
        for r in 0..9 {
            long_out_step::<L, false, false>(y, w, ov, out, sb, r);
        }
    } else {
        for k in 0..4 {
            long_out_step::<L, false, true>(y, w, ov, out, sb, 2 * k);
            long_out_step::<L, true, false>(y, w, ov, out, sb, 2 * k + 1);
        }
        long_out_step::<L, false, true>(y, w, ov, out, sb, 8);
    }
}

/// A short subband: the 12-point IMDCTs of windows 0, 1, 2 (`x[w]`) at offsets 6, 12, 18 of
/// the 36 values, overlap-add. Not inlined (see `long_subband`).
#[inline(never)]
fn short_subband<L: Lane>(
    x: &[[i32; 6]; 3],
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    let w0 = imdct12::<L>(&x[0]);
    let w1 = imdct12::<L>(&x[1]);
    let w2 = imdct12::<L>(&x[2]);
    for t in 0..6 {
        put(out, sb, t, ov[t]);
        put(out, sb, t + 6, sat(ov[t + 6] as i64 + w0[t]));
        put(out, sb, t + 12, sat(ov[t + 12] as i64 + w0[t + 6] + w1[t]));
        ov[t] = sat(w1[t + 6] + w2[t]);
        ov[t + 6] = sat(w2[t + 6]);
        ov[t + 12] = 0;
    }
}

/// A subband with no input: the overlap alone.
fn silent_subband(ov: &mut [i32; 18], out: &mut [[i32; 32]; 18], sb: usize) {
    let sb = sb & 31;
    if sb & 1 == 0 {
        for (row, v) in out.iter_mut().zip(ov.iter_mut()) {
            row[sb] = *v;
            *v = 0;
        }
    } else {
        for (t, (row, v)) in out.iter_mut().zip(ov.iter_mut()).enumerate() {
            row[sb] = if t & 1 == 1 { v.saturating_neg() } else { *v };
            *v = 0;
        }
    }
}

/// OR of `v ^ (v >> 31)`: 0 when every element is 0 or -1, and below `FAST_LIMIT` when every
/// element lies in `-FAST_LIMIT..FAST_LIMIT` (1-instruction `eor` on ARM vs `cmp + rsbmi`).
fn fast_magnitude<'a>(x: impl IntoIterator<Item = &'a i32>) -> u32 {
    x.into_iter().fold(0, |m, &v| m | (v ^ (v >> 31)) as u32)
}

/// The alias-reduction butterflies across the boundary below subband `sb`. Each sum is rounded
/// to a multiple of 2 Q26 units (its high word, doubled with saturation): at most 1 unit off,
/// where two `mulh` products would be up to 4 and break SPEC 5's bound.
#[inline(never)]
fn alias(xr: &mut [i32; 576], sb: usize) {
    let Some(mid) = 18usize.checked_mul(sb) else {
        return;
    };
    let Some(lo) = mid.checked_sub(8) else {
        return;
    };
    let Some(win) = xr.get_mut(lo..mid + 8) else {
        return;
    };
    let Ok(win) = <&mut [i32; 16]>::try_from(win) else {
        return;
    };
    for i in 0..8 {
        let (bu, bd) = (win[7 - i] as i64, win[8 + i] as i64);
        let (cs, ca) = (CS[i] as i64, CA[i] as i64);
        let a = (((1i64 << 31) + bu * cs + bd * -ca) >> 32) as i32;
        let b = (((1i64 << 31) + bd * cs + bu * ca) >> 32) as i32;
        win[7 - i] = a.saturating_add(a);
        win[8 + i] = b.saturating_add(b);
    }
}

/// Short-block subband `sb` by window: frequencies 6 sb..6 sb + 5 of each window, read from
/// their lines before reordering. `band` is a cursor into the short bands, carried from one
/// subband to the next (start at 0).
fn gather(xr: &[i32; 576], s: &[u16; 14], sb: usize, band: &mut usize) -> [[i32; 6]; 3] {
    let mut x = [[0; 6]; 3];
    for k in 0..6 {
        let f = 6 * sb + k;
        while *band < 12 && f >= s[*band + 1] as usize {
            *band += 1;
        }
        let b = (*band).min(12);
        let lo = s[b] as usize;
        let width = s[b + 1] as usize - lo;
        // Line 3 lo + (f - lo) of window 0; the next windows follow `width` lines apart, the
        // last below 3 s[band + 1] <= 576.
        let line = 2 * lo + f;
        for (w, xw) in x.iter_mut().enumerate() {
            xw[k] = xr.get(line + w * width).copied().unwrap_or(0);
        }
    }
    x
}

/// One granule of one channel: `xr` (Q26, alias-reduced in place, so clobbered) to
/// `out[t][sb]`, the Q26 subband sample of time slot t and subband sb, frequency inversion
/// included. `overlap` is the channel's state from the previous granule (all zero after a
/// reset) and is updated. The block is short when `window_switching && block_type == 2`, and
/// mixed when `mixed_block` is also set (R7a).
pub fn hybrid(
    xr: &mut [i32; 576],
    gc: &GranuleChannel,
    h: &Header,
    overlap: &mut [[i32; 18]; 32],
    out: &mut [[i32; 32]; 18],
) {
    let short = gc.window_switching && gc.block_type == 2;
    let n_long = match (short, gc.mixed_block) {
        (false, _) => 32,
        (true, true) => sfb::mixed_long_subbands(h),
        (true, false) => 0,
    };
    let long_win = match (gc.window_switching, gc.block_type) {
        (true, 1) => START,
        (true, 3) => STOP,
        _ => NORMAL,
    };
    // Lines from `nz` on are 0, so boundaries with 8 zero lines on both sides are skipped.
    let nz = xr.iter().rposition(|&v| v != 0).map_or(0, |i| i + 1);
    let active_long = if nz == 0 {
        0
    } else {
        n_long.min((nz + 7) / 18 + 1)
    };
    for sb in 1..active_long {
        alias(xr, sb);
    }
    let xr: &[i32; 576] = xr;
    let (long, _) = xr.as_chunks::<18>();
    let s = sfb::short(h);
    let mut band = 0;
    for (sb, ov) in overlap.iter_mut().enumerate() {
        if sb < n_long {
            if sb >= active_long {
                silent_subband(ov, out, sb);
            } else {
                let x = &long[sb];
                match fast_magnitude(x) {
                    0 if x.iter().all(|&v| v == 0) => silent_subband(ov, out, sb),
                    m if m < FAST_LIMIT => long_subband::<i32>(x, long_win, ov, out, sb),
                    _ => long_subband::<i64>(x, long_win, ov, out, sb),
                }
            }
        } else {
            let x = gather(xr, s, sb, &mut band);
            let flat = x.as_flattened();
            match fast_magnitude(flat) {
                0 if flat.iter().all(|&v| v == 0) => silent_subband(ov, out, sb),
                m if m < FAST_LIMIT => short_subband::<i32>(&x, ov, out, sb),
                _ => short_subband::<i64>(&x, ov, out, sb),
            }
        }
    }
}
