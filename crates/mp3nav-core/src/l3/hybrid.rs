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
    /// Rotation entry at `idx` from the lane's rotation table (`ROT31`/`ROT62`).
    fn rot_at(idx: usize) -> Self::Rot;
    /// 18-point DCT-IV (split so `i32` runs straight-line with zero `memclr` and zero input
    /// spills, and cold `i64` stays looped for size and stack).
    fn dct4_18(x: &[i32; 18]) -> [Self; 18];
    /// 12-point IMDCT of one short window (dispatched to concrete `i32`/`i64` entry points).
    fn imdct12(x: &[i32; 6]) -> [i64; 12];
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
    const C1: i32 = 2_017_974_537; // cos(pi/9), Q31
    const C2: i32 = 1_645_067_915; // cos(2pi/9), Q31
    const S1: i32 = 2_114_858_546; // cos(pi/18), Q31
    const S5: i32 = 1_380_375_881; // cos(5pi/18), Q31
    #[inline(always)]
    fn rot_at(idx: usize) -> [i32; 2] {
        ROT31[idx.min(ROT31.len() - 1)]
    }
    #[inline(always)]
    fn dct4_18(x: &[i32; 18]) -> [i32; 18] {
        dct4_18_i32(x)
    }
    #[inline(always)]
    fn imdct12(x: &[i32; 6]) -> [i64; 12] {
        imdct12_i32(x)
    }
    #[inline(always)]
    fn load(x: i32) -> i32 {
        x << 1
    }
    #[inline(always)]
    fn half(self) -> i32 {
        self >> 1
    }
    #[inline(always)]
    fn sqrt3_2(self) -> i32 {
        2 * mulh(self, SQRT3_2_31)
    }
    #[inline(always)]
    fn rot(a: i32, b: i32, [c, s]: [i32; 2]) -> (i32, i32) {
        (2 * (mulh(a, c) + mulh(b, s)), 2 * (mulh(b, c) - mulh(a, s)))
    }
    #[inline(always)]
    fn pre18(k: usize) -> [i32; 2] {
        let k = k.min(8);
        [WIN31_I32[NORMAL][17 - k], WIN31_I32[NORMAL][k]]
    }
    #[inline(always)]
    fn mul_add(a: i32, c1: i32, b: i32, c2: i32) -> i32 {
        2 * (mulh(a, c1) + mulh(b, c2))
    }
    /// Q27 x Q31 / 2^32 is Q26: no doubling.
    #[inline(always)]
    fn win(self, w: usize, i: usize) -> i64 {
        mulh(self, WIN31_I32[w.min(SHORT)][i.min(35)]) as i64
    }
    // `v` is a `win` product, an exact i32 here: these saturate
    // only the 32-bit sum (one qadd/qsub on ARMv6), and narrowing is exact.
    #[inline(always)]
    fn add_sat(ov: i32, v: i64) -> i32 {
        ov.saturating_add(v as i32)
    }
    #[inline(always)]
    fn sub_sat(ov: i32, v: i64) -> i32 {
        ov.saturating_sub(v as i32)
    }
    #[inline(always)]
    fn narrow(v: i64) -> i32 {
        v as i32
    }
}

impl Lane for i64 {
    type Rot = [i64; 2];
    type Scalar = i64;
    const C1: i64 = 4_333_567_320_897_763_126; // cos(pi/9), Q62
    const C2: i64 = 3_532_756_447_825_785_444; // cos(2pi/9), Q62
    const S1: i64 = 4_541_624_145_405_292_212; // cos(pi/18), Q62
    const S5: i64 = 2_964_334_632_409_774_423; // cos(5pi/18), Q62
    #[inline(always)]
    fn rot_at(idx: usize) -> [i64; 2] {
        ROT62[idx.min(ROT62.len() - 1)]
    }
    #[inline(always)]
    fn dct4_18(x: &[i32; 18]) -> [i64; 18] {
        dct4_18_i64(x)
    }
    #[inline(always)]
    fn imdct12(x: &[i32; 6]) -> [i64; 12] {
        imdct12_i64(x)
    }
    #[inline(always)]
    fn load(x: i32) -> i64 {
        (x as i64) << WIDE_FRAC
    }
    #[inline(always)]
    fn half(self) -> i64 {
        self >> 1
    }
    #[inline(always)]
    fn sqrt3_2(self) -> i64 {
        ((self as i128 * SQRT3_2_62 as i128 + (1 << 61)) >> 62) as i64
    }
    #[inline(always)]
    fn rot(a: i64, b: i64, [c, s]: [i64; 2]) -> (i64, i64) {
        let (a, b, c, s) = (a as i128, b as i128, c as i128, s as i128);
        (
            ((a * c + b * s + (1 << 61)) >> 62) as i64,
            ((b * c - a * s + (1 << 61)) >> 62) as i64,
        )
    }
    #[inline(always)]
    fn pre18(k: usize) -> [i64; 2] {
        let k = k.min(8);
        [WIN62[NORMAL][17 - k], WIN62[NORMAL][k]]
    }
    #[inline(always)]
    fn mul_add(a: i64, c1: i64, b: i64, c2: i64) -> i64 {
        ((a as i128 * c1 as i128 + b as i128 * c2 as i128 + (1 << 61)) >> 62) as i64
    }
    #[inline(always)]
    fn win(self, w: usize, i: usize) -> i64 {
        const S: u32 = 62 + WIDE_FRAC;
        ((self as i128 * WIN62[w.min(SHORT)][i.min(35)] as i128 + (1 << (S - 1))) >> S) as i64
    }
    #[inline(always)]
    fn add_sat(ov: i32, v: i64) -> i32 {
        sat(ov as i64 + v)
    }
    #[inline(always)]
    fn sub_sat(ov: i32, v: i64) -> i32 {
        sat(ov as i64 - v)
    }
    #[inline(always)]
    fn narrow(v: i64) -> i32 {
        sat(v)
    }
}

/// A complex value (re, im).
type Cx<L> = (L, L);

/// 3-point DFT X_m = sum_n x_n e^(-2 pi i nm/3).
#[inline(always)]
fn dft3<L: Lane>(a: Cx<L>, b: Cx<L>, c: Cx<L>) -> [Cx<L>; 3] {
    let (sr, si) = (b.0 + c.0, b.1 + c.1);
    let (dr, di) = (b.0 - c.0, b.1 - c.1);
    let (tr, ti) = (a.0 - sr.half(), a.1 - si.half());
    let (er, ei) = (di.sqrt3_2(), dr.sqrt3_2());
    [(a.0 + sr, a.1 + si), (tr + er, ti - ei), (tr - er, ti + ei)]
}

/// 9-point DCT-II: `C[m] = sum_{k=0}^8 u[k] cos(pi * m * (2k + 1) / 18)`, 14 multiplies.
#[inline(always)]
fn dct2_9_body<L: Lane>(u: &[L; 9]) -> [L; 9] {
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

// Keep `dct2_9_i32` out of line: inlining it previously cost +0.50M instr/s and +2.6 KB.
// Write even outputs directly into `out` before computing the odd half so `c0,c2,c4,c6,c8`
// don't stay live across `d0..d3`.
#[inline(never)]
fn dct2_9_i32(u: &[i32; 9]) -> [i32; 9] {
    let mut out = [0i32; 9];
    let s0 = u[0] + u[8];
    let s1 = u[1] + u[7];
    let s2 = u[2] + u[6];
    let s3 = u[3] + u[5];
    let s4 = u[4];
    out[0] = s0 + s1 + s2 + s3 + s4;
    out[6] = (s0 + s2 + s3).half() - (s1 + s4);
    let t = s1.half() - s4;
    out[2] = i32::mul_add(s0 - s2, i32::C1, s2 - s3, i32::C2) + t;
    out[4] = i32::mul_add(s3 - s2, i32::C1, s0 - s3, i32::C2) - t;
    out[8] = i32::mul_add(s0 - s3, i32::C1, s2 - s0, i32::C2) - t;

    let d0 = u[0] - u[8];
    let d1 = u[1] - u[7];
    let d2 = u[2] - u[6];
    let d3 = u[3] - u[5];
    out[3] = (d0 - d2 - d3).sqrt3_2();
    let p1 = d1.sqrt3_2();
    out[1] = i32::mul_add(d0 + d3, i32::S1, d2 - d3, i32::S5) + p1;
    out[5] = i32::mul_add(d3 - d2, i32::S1, d0 + d2, i32::S5) - p1;
    out[7] = i32::mul_add(d0 + d2, i32::S1, -(d0 + d3), i32::S5) - p1;
    out
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn dct2_9_i64(u: &[i64; 9]) -> [i64; 9] {
    dct2_9_body(u)
}

/// 18-point DCT-IV on the hot `i32` lane: interleaved straight-line writes to `u`, `v`, and `y`
/// preserve pairing (zero input spills, zero bottom-up literal reloads) and let DSE delete all
/// three `memclr` calls in `-s` and `O3` without `for m in 1..9`.
#[inline(always)]
fn dct4_18_i32(x: &[i32; 18]) -> [i32; 18] {
    let (mut u, mut v) = ([0i32; 9], [0i32; 9]);
    macro_rules! pre {
        ($k:expr) => {{
            let (uk, vk) = i32::rot(i32::load(x[$k]), i32::load(x[17 - $k]), i32::pre18($k));
            u[$k] = uk;
            v[$k] = if $k & 1 == 0 { vk } else { -vk };
        }};
    }
    pre!(0);
    pre!(1);
    pre!(2);
    pre!(3);
    pre!(4);
    pre!(5);
    pre!(6);
    pre!(7);
    pre!(8);
    let c = dct2_9_i32(&u);
    let s = dct2_9_i32(&v);
    let mut y = [0i32; 18];
    y[0] = c[0];
    y[17] = -s[0];
    macro_rules! mix {
        ($m:expr) => {{
            let (cm, sm) = (c[$m], s[9 - $m]);
            y[2 * $m] = cm + sm;
            y[2 * $m - 1] = cm - sm;
        }};
    }
    mix!(1);
    mix!(2);
    mix!(3);
    mix!(4);
    mix!(5);
    mix!(6);
    mix!(7);
    mix!(8);
    y
}

/// 18-point DCT-IV on the cold `i64` lane, kept looped for size and stack.
#[inline(always)]
fn dct4_18_i64(x: &[i32; 18]) -> [i64; 18] {
    let (mut u, mut v) = ([0i64; 9], [0i64; 9]);
    for k in 0..9 {
        let k = k.min(8);
        let (a, b) = (i64::load(x[k]), i64::load(x[17 - k]));
        let (uk, vk) = i64::rot(a, b, i64::pre18(k));
        u[k] = uk;
        v[k] = if k & 1 == 0 { vk } else { -vk };
    }
    let c = dct2_9_i64(&u);
    let s = dct2_9_i64(&v);
    let mut y = [0i64; 18];
    y[0] = c[0];
    y[17] = -s[0];
    for m in 1..9 {
        let m = m.clamp(1, 8);
        let sm = s[9 - m];
        y[2 * m] = c[m] + sm;
        y[2 * m - 1] = c[m] - sm;
    }
    y
}

/// 6-point DCT-IV on the hot `i32` lane through a 3-point complex DFT (module docs).
#[inline(always)]
fn dct4_6_i32(x: &[i32; 6]) -> [i32; 6] {
    let v0 = (i32::load(x[0]), i32::load(x[5]));
    let v1 = i32::rot(i32::load(x[2]), i32::load(x[3]), i32::rot_at(PRE6));
    let v2 = i32::rot(i32::load(x[4]), i32::load(x[1]), i32::rot_at(PRE6 + 1));
    let [a, b, c] = dft3(v0, v1, v2);
    let (z0r, z0i) = i32::rot(a.0, a.1, i32::rot_at(POST6));
    let (z1r, z1i) = i32::rot(b.0, b.1, i32::rot_at(POST6 + 1));
    let (z2r, z2i) = i32::rot(c.0, c.1, i32::rot_at(POST6 + 2));
    [z0r, -z2i, z1r, -z1i, z2r, -z0i]
}

/// 6-point DCT-IV on the cold `i64` lane, kept looped to avoid duplicating `i128` rotations.
#[inline(always)]
fn dct4_6_i64(x: &[i32; 6]) -> [i64; 6] {
    let v0 = (i64::load(x[0]), i64::load(x[5]));
    let v1 = i64::rot(i64::load(x[2]), i64::load(x[3]), i64::rot_at(PRE6));
    let v2 = i64::rot(i64::load(x[4]), i64::load(x[1]), i64::rot_at(PRE6 + 1));
    let mut y = [0i64; 6];
    for (m, (re, im)) in dft3(v0, v1, v2).into_iter().enumerate() {
        let m = m.min(2);
        let (zr, zi) = i64::rot(re, im, i64::rot_at(POST6 + m));
        y[2 * m] = zr;
        y[5 - 2 * m] = -zi;
    }
    y
}

/// The 12-point IMDCT of one short window, windowed, in Q26 (straight-line on the hot `i32`
/// lane to avoid `memclr8`; looped on the cold `i64` lane to keep `i128` multiplies compact).
fn imdct12_i32(x: &[i32; 6]) -> [i64; 12] {
    let y = dct4_6_i32(x);
    let (p0, q0) = (y[3], -y[2]);
    let (p1, q1) = (y[4], -y[1]);
    let (p2, q2) = (y[5], -y[0]);
    [
        p0.win(SHORT, 0),
        p1.win(SHORT, 1),
        p2.win(SHORT, 2),
        -p2.win(SHORT, 3),
        -p1.win(SHORT, 4),
        -p0.win(SHORT, 5),
        q0.win(SHORT, 6),
        q1.win(SHORT, 7),
        q2.win(SHORT, 8),
        q2.win(SHORT, 9),
        q1.win(SHORT, 10),
        q0.win(SHORT, 11),
    ]
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn imdct12_i64(x: &[i32; 6]) -> [i64; 12] {
    let y = dct4_6_i64(x);
    let mut z = [0; 12];
    for r in 0..3 {
        let r = r.min(2);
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
#[inline(always)]
fn long_subband_body<L: Lane>(
    x: &[i32; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    let y = L::dct4_18(x);
    if sb & 1 == 0 {
        long_out::<L, false>(&y, w, ov, out, sb);
    } else {
        long_out::<L, true>(&y, w, ov, out, sb);
    }
}

#[inline(never)]
fn long_subband_i32(
    x: &[i32; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    long_subband_body::<i32>(x, w, ov, out, sb);
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn long_subband_i64(
    x: &[i32; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    long_subband_body::<i64>(x, w, ov, out, sb);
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
        let sb = sb & 31;
        for r in 0..9 {
            let r = r.min(8);
            let (p, q) = (y[9 + r], -y[8 - r]);
            let a = L::add_sat(ov[r], p.win(w, r));
            let b = L::sub_sat(ov[17 - r], p.win(w, 17 - r));
            let (oa, ob) = if r & 1 == 0 {
                (a, b.saturating_neg())
            } else {
                (a.saturating_neg(), b)
            };
            out[r][sb] = oa;
            out[17 - r][sb] = ob;
            ov[r] = L::narrow(q.win(w, 18 + r));
            ov[17 - r] = L::narrow(q.win(w, 35 - r));
        }
    }
}

/// A short subband: the 12-point IMDCTs of windows 0, 1, 2 (`x[w]`) at offsets 6, 12, 18 of
/// the 36 values, overlap-add. Not inlined (see `long_subband`).
#[inline(always)]
fn short_subband_body<L: Lane>(
    x: &[[i32; 6]; 3],
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    let w0 = L::imdct12(&x[0]);
    let w1 = L::imdct12(&x[1]);
    let w2 = L::imdct12(&x[2]);
    for t in 0..6 {
        let t = t.min(5);
        put(out, sb, t, ov[t]);
        put(out, sb, t + 6, sat(ov[t + 6] as i64 + w0[t]));
        put(out, sb, t + 12, sat(ov[t + 12] as i64 + w0[t + 6] + w1[t]));
        ov[t] = sat(w1[t + 6] + w2[t]);
        ov[t + 6] = sat(w2[t + 6]);
        ov[t + 12] = 0;
    }
}

#[inline(never)]
fn short_subband_i32(
    x: &[[i32; 6]; 3],
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    short_subband_body::<i32>(x, ov, out, sb);
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn short_subband_i64(
    x: &[[i32; 6]; 3],
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    short_subband_body::<i64>(x, ov, out, sb);
}

/// A subband with no input: the overlap alone.
#[inline(never)]
fn silent_subband(ov: &mut [i32; 18], out: &mut [[i32; 32]; 18], sb: usize) {
    let sb = sb & 31;
    if sb & 1 == 0 {
        macro_rules! even {
            ($t:expr) => {{
                out[$t][sb] = ov[$t];
                ov[$t] = 0;
            }};
        }
        even!(0);
        even!(1);
        even!(2);
        even!(3);
        even!(4);
        even!(5);
        even!(6);
        even!(7);
        even!(8);
        even!(9);
        even!(10);
        even!(11);
        even!(12);
        even!(13);
        even!(14);
        even!(15);
        even!(16);
        even!(17);
    } else {
        macro_rules! odd_pair {
            ($t:expr) => {{
                out[$t][sb] = ov[$t];
                out[$t + 1][sb] = ov[$t + 1].saturating_neg();
                ov[$t] = 0;
                ov[$t + 1] = 0;
            }};
        }
        odd_pair!(0);
        odd_pair!(2);
        odd_pair!(4);
        odd_pair!(6);
        odd_pair!(8);
        odd_pair!(10);
        odd_pair!(12);
        odd_pair!(14);
        odd_pair!(16);
    }
}

/// OR of `v ^ (v >> 31)`: 0 when every element is 0 or -1, and below `FAST_LIMIT` when every
/// element lies in `-FAST_LIMIT..FAST_LIMIT` (1-instruction `eor` on ARM vs `cmp + rsbmi`).
fn fast_magnitude<'a>(x: impl IntoIterator<Item = &'a i32>) -> u32 {
    x.into_iter().fold(0, |m, &v| m | (v ^ (v >> 31)) as u32)
}

#[inline(always)]
fn fast_magnitude_18(x: &[i32; 18]) -> u32 {
    macro_rules! mag6 {
        ($i:expr) => {{
            let a = x[$i];
            let b = x[$i + 1];
            let c = x[$i + 2];
            let d = x[$i + 3];
            let e = x[$i + 4];
            let f = x[$i + 5];
            (a ^ (a >> 31)) as u32
                | (b ^ (b >> 31)) as u32
                | (c ^ (c >> 31)) as u32
                | (d ^ (d >> 31)) as u32
                | (e ^ (e >> 31)) as u32
                | (f ^ (f >> 31)) as u32
        }};
    }
    mag6!(0) | mag6!(6) | mag6!(12)
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn all_zero_18(x: &[i32; 18]) -> bool {
    x.iter().all(|&v| v == 0)
}

/// Index past the last non-zero value in `xr[..limit.min(576)]`, scanning 4 words at a time.
fn last_nonzero(xr: &[i32; 576], limit: usize) -> usize {
    let slice = xr.get(..limit.min(576)).unwrap_or(&[]);
    let (chunks, tail) = slice.as_chunks::<4>();
    if let Some(i) = tail.iter().rposition(|&v| v != 0) {
        return chunks.len() * 4 + i + 1;
    }
    for (ci, &[a, b, c, d]) in chunks.iter().enumerate().rev() {
        if (a | b | c | d) != 0 {
            let base = ci * 4;
            return if d != 0 {
                base + 4
            } else if c != 0 {
                base + 3
            } else if b != 0 {
                base + 2
            } else {
                base + 1
            };
        }
    }
    0
}

/// The alias-reduction butterflies across the boundary below subband `sb`. Each sum is rounded
/// to a multiple of 2 Q26 units (its high word, doubled with saturation): at most 1 unit off,
/// where two `mulh` products would be up to 4 and break SPEC 5's bound.
#[inline(never)]
fn alias(xr: &mut [i32; 576], sb: usize) {
    if sb == 0 || sb >= 32 {
        return;
    }
    let mid = 18 * sb;
    let Some(win) = xr.get_mut(mid - 8..mid + 8) else {
        return;
    };
    let Ok(win) = <&mut [i32; 16]>::try_from(win) else {
        return;
    };
    macro_rules! bfly {
        ($i:expr) => {{
            let (bu, bd) = (win[7 - $i] as i64, win[8 + $i] as i64);
            let cs = CS[$i] as i64;
            let ca = CA[$i] as i64;
            let nca = -ca;
            let a = (((1i64 << 31) + bu * cs + bd * nca) >> 32) as i32;
            let b = (((1i64 << 31) + bd * cs + bu * ca) >> 32) as i32;
            win[7 - $i] = a.saturating_add(a);
            win[8 + $i] = b.saturating_add(b);
        }};
    }
    bfly!(0);
    bfly!(1);
    bfly!(2);
    bfly!(3);
    bfly!(4);
    bfly!(5);
    bfly!(6);
    bfly!(7);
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
    hybrid_bounded(xr, 576, gc, h, overlap, out);
}

/// Short/mixed subband tail (`n_long..32`): out of line so `sfb::short(h)` and `gather`'s 72 B
/// local buffer stay out of `Decoder::frame_l3`'s hot long-block path and stack frame.
#[inline(never)]
#[optimize(size)]
fn hybrid_short_tail(
    xr: &[i32; 576],
    h: &Header,
    overlap: &mut [[i32; 18]; 32],
    out: &mut [[i32; 32]; 18],
    n_long: usize,
) {
    let s = sfb::short(h);
    let mut band = 0;
    if let Some(rest) = overlap.get_mut(n_long..) {
        for (i, ov) in rest.iter_mut().enumerate() {
            let sb = n_long + i;
            let x = gather(xr, s, sb, &mut band);
            let flat = x.as_flattened();
            match fast_magnitude(flat) {
                0 if flat.iter().all(|&v| v == 0) => silent_subband(ov, out, sb),
                m if m < FAST_LIMIT => short_subband_i32(&x, ov, out, sb),
                _ => short_subband_i64(&x, ov, out, sb),
            }
        }
    }
}

/// Like `hybrid`, when lines at or above `limit` are known to be zero.
/// Inlined into `Decoder::frame_l3` (its sole ARM caller) to avoid an extra 172 B stack frame.
#[inline(always)]
pub(crate) fn hybrid_bounded(
    xr: &mut [i32; 576],
    limit: usize,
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
    let nz = last_nonzero(xr, limit);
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
    for (sb, ov) in overlap.iter_mut().enumerate().take(active_long) {
        if let Some(x) = long.get(sb) {
            match fast_magnitude_18(x) {
                0 if all_zero_18(x) => silent_subband(ov, out, sb),
                m if m < FAST_LIMIT => long_subband_i32(x, long_win, ov, out, sb),
                _ => long_subband_i64(x, long_win, ov, out, sb),
            }
        }
    }
    if let Some(rest) = overlap.get_mut(active_long..n_long) {
        for (i, ov) in rest.iter_mut().enumerate() {
            silent_subband(ov, out, active_long + i);
        }
    }
    if n_long < 32 {
        hybrid_short_tail(xr, h, overlap, out, n_long);
    }
}
