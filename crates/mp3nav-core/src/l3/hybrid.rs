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
    CA, CS, NORMAL, POST6, POST18, PRE6, PRE18, ROT31, ROT62, SHORT, SQRT3_2_31, SQRT3_2_62, START,
    STOP, W9, WIN31, WIN62,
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
    const ZERO: Self;
    /// The lane's rotation table (`ROT31`/`ROT62`); callers slice the ranges they use, so no
    /// per-rotation index clamp is needed (plan 5).
    const ROTS: &'static [Self::Rot];
    fn load(x: i32) -> Self;
    /// self / 2, rounded down.
    fn half(self) -> Self;
    /// self sqrt(3)/2.
    fn sqrt3_2(self) -> Self;
    /// (a + ib) e^(-it) for rotation `(cos t, sin t)` from `ROTS`.
    fn rot(a: Self, b: Self, e: Self::Rot) -> (Self, Self);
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
    const ROTS: &'static [Self::Rot] = &ROT31;
    const ZERO: i32 = 0;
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
    const ROTS: &'static [Self::Rot] = &ROT62;
    const ZERO: i64 = 0;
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

/// 18-point DCT-IV through a 9-point complex DFT (module docs).
fn dct4_18<L: Lane>(x: &[i32; 18]) -> [L; 18] {
    let mut v = [(L::ZERO, L::ZERO); 9];
    for (n, v) in v.iter_mut().enumerate() {
        let (a, b) = (L::load(x[2 * n]), L::load(x[17 - 2 * n]));
        *v = (a, b);
    }
    for (v, &e) in v[1..].iter_mut().zip(&L::ROTS[PRE18..PRE18 + 8]) {
        *v = L::rot(v.0, v.1, e);
    }
    // First DFT3 stage in place, transposed (plan 5): slot 3*m1 + n2 holds a[n2][m1], so
    // stage n2 reads slots n2, n2+3, n2+6 and overwrites exactly those — one array instead
    // of two in `long_subband`'s frame (the pair was 288 B of the i64 lane's 432 B of
    // DCT locals at opt-level "s").
    for n2 in 0..3 {
        let r = dft3(v[n2], v[n2 + 3], v[n2 + 6]);
        v[n2] = r[0];
        v[n2 + 3] = r[1];
        v[n2 + 6] = r[2];
    }
    // W9^(n2 m1) on a[m1][n2] = v[3*m1 + n2]: v[4] = a[1][1] (W9^1), v[5] = a[1][2] and
    // v[7] = a[2][1] (W9^2), v[8] = a[2][2] (W9^4).
    let tw = &L::ROTS[W9..W9 + 3];
    v[4] = L::rot(v[4].0, v[4].1, tw[0]);
    v[5] = L::rot(v[5].0, v[5].1, tw[1]);
    v[7] = L::rot(v[7].0, v[7].1, tw[1]);
    v[8] = L::rot(v[8].0, v[8].1, tw[2]);
    // Second DFT3 stage in place over `v` viewed as 18 reals (slot 2i = v[i].0, slot
    // 2i+1 = v[i].1; plan 5): each m1 iteration's writes (flat slots 2m and 17-2m for
    // m = m1, m1+3, m1+6) overwrite slots whose inputs are already in registers (the
    // dft3 result) or saved in scalars for the later iterations that still need them:
    // v[3].0 / v[5].1 / v[6].0 / v[8].1 are saved before m1 = 0's writes and fed into
    // m1 = 1's and m1 = 2's dft3 inputs directly (not restored into `v`: those slots
    // hold m1 = 0's outputs by then); v[7].0 / v[7].1 likewise across m1 = 1. This drops
    // the separate [L; 18] output array from `long_subband`'s frame. The loop body is
    // shared: the unrolled form cost 2.3 KiB of size-build text for the same O3 speed.
    let (mut s30, mut s51, mut s60, mut s81, mut s70, mut s71) =
        (L::ZERO, L::ZERO, L::ZERO, L::ZERO, L::ZERO, L::ZERO);
    for m1 in 0..3 {
        let (a0, a1, a2) = match m1 {
            0 => {
                s30 = v[3].0;
                s51 = v[5].1;
                s60 = v[6].0;
                s81 = v[8].1;
                (v[0], v[1], v[2])
            }
            1 => {
                s70 = v[7].0;
                s71 = v[7].1;
                ((s30, v[3].1), v[4], (v[5].0, s51))
            }
            _ => ((s60, v[6].1), (s70, s71), (v[8].0, s81)),
        };
        for (m2, (re, im)) in dft3(a0, a1, a2).into_iter().enumerate() {
            let m = m1 + 3 * m2;
            let (zr, zi) = L::rot(re, im, L::ROTS[POST18 + m]);
            // `get_mut` keeps this free of panic paths at every optimisation level (the
            // computed indexes are not provable at opt-level "s").
            if let Some(slot) = v.get_mut(m) {
                slot.0 = zr;
            }
            if let Some(slot) = v.get_mut(8 - m) {
                slot.1 = -zi;
            }
        }
    }
    let mut y = [L::ZERO; 18];
    for i in 0..9 {
        y[2 * i] = v[i].0;
        y[2 * i + 1] = v[i].1;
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

/// `long_subband`'s window, overlap-add and frequency inversion, which only an ODD subband has.
#[inline(always)]
fn long_out<L: Lane, const ODD: bool>(
    y: &[L; 18],
    w: usize,
    ov: &mut [i32; 18],
    out: &mut [[i32; 32]; 18],
    sb: usize,
) {
    let sb = sb & 31; // sb < 32 always: no bounds check, no panic path
    for r in 0..9 {
        let (p, q) = (y[9 + r], -y[8 - r]);
        let a = L::add_sat(ov[r], p.win(w, r));
        let b = L::sub_sat(ov[17 - r], p.win(w, 17 - r));
        // One of the time slots r and 17 - r is odd.
        let (neg_a, neg_b) = (ODD && r & 1 == 1, ODD && r & 1 == 0);
        out[r][sb] = if neg_a { a.saturating_neg() } else { a };
        out[17 - r][sb] = if neg_b { b.saturating_neg() } else { b };
        ov[r] = L::narrow(q.win(w, 18 + r));
        ov[17 - r] = L::narrow(q.win(w, 35 - r));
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
    for (t, v) in ov.iter_mut().enumerate() {
        put(out, sb, t, *v);
        *v = 0;
    }
}

/// OR of the magnitudes: 0 when all are 0, below `FAST_LIMIT` when all are.
fn magnitude<'a>(x: impl IntoIterator<Item = &'a i32>) -> u32 {
    x.into_iter().fold(0, |m, &v| m | v.unsigned_abs())
}

/// The alias-reduction butterflies across the boundary below subband `sb`. Each sum is rounded
/// to a multiple of 2 Q26 units (its high word, doubled with saturation): at most 1 unit off,
/// where two `mulh` products would be up to 4 and break SPEC 5's bound.
fn alias(xr: &mut [i32; 576], sb: usize) {
    for i in 0..8 {
        let (u, d) = (18 * sb - 1 - i, 18 * sb + i);
        let (bu, bd) = (xr[u] as i64, xr[d] as i64);
        let (cs, ca) = (CS[i] as i64, CA[i] as i64);
        let a = ((bu * cs + bd * -ca + (1 << 31)) >> 32) as i32;
        let b = ((bd * cs + bu * ca + (1 << 31)) >> 32) as i32;
        xr[u] = a.saturating_add(a);
        xr[d] = b.saturating_add(b);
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
    for sb in 1..n_long.min((nz + 7) / 18 + 1) {
        alias(xr, sb);
    }
    let xr: &[i32; 576] = xr;
    let (long, _) = xr.as_chunks::<18>();
    let s = sfb::short(h);
    let mut band = 0;
    for (sb, ov) in overlap.iter_mut().enumerate() {
        if sb < n_long {
            let x = &long[sb];
            match magnitude(x) {
                0 => silent_subband(ov, out, sb),
                m if m < FAST_LIMIT => long_subband::<i32>(x, long_win, ov, out, sb),
                _ => long_subband::<i64>(x, long_win, ov, out, sb),
            }
        } else {
            let x = gather(xr, s, sb, &mut band);
            match magnitude(x.as_flattened()) {
                0 => silent_subband(ov, out, sb),
                m if m < FAST_LIMIT => short_subband::<i32>(&x, ov, out, sb),
                _ => short_subband::<i64>(&x, ov, out, sb),
            }
        }
    }
}
