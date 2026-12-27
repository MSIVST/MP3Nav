//! Polyphase synthesis (ISO/IEC 11172-3 Annex A.2; SPEC 4.2, 4.4): each time slot's 32 Q26
//! subband samples of one channel to 32 PCM samples.
//!
//! Annex A shifts V_i = sum_k cos((16 + i)(2k + 1) pi/64) S_k (i < 64) into a 1024-value FIFO
//! and sums, for output j, the 16 values U_(j + 32i) D_(j + 32i), where U_(64m + j) is element j
//! of the V 2m slots old and U_(64m + 32 + j) element 32 + j of the V 2m + 1 slots old.
//!
//! - **Half of V is kept.** With X_n = sum_k S_k cos(n (2k + 1) pi/64) (the 32-point DCT-II,
//!   n < 32) and X_32 = 0, X_(64-n) = -X_n, X_(64+n) = -X_n: V_i = X_(16+i) for i < 16,
//!   V_16 = 0, V_i = -X_(48-i) for 16 < i < 48 and V_i = -X_(i-48) for i >= 48. Each slot
//!   keeps X_0..X_31.
//! - **Window.** With a_m = X_(16+j) of the slot 2m old and b_m = X_(16-j) of the slot 2m + 1
//!   old (m < 8), for 0 < j < 16:
//!   - out_j = sum_m a_m D_(64m+j) - b_m D_(64m+32+j),
//!   - out_(32-j) = -sum_m (a_m D_(64m+32-j) + b_m D_(64m+64-j)),
//!
//!   so each pair shares its 16 history values. out_0 = sum_m X_16 (2m old) D_64m - X_16
//!   (2m + 1 old) D_(64m+32), and out_16 = -sum_m X_0 (2m + 1 old) D_(64m+48).
//! - **Fast DCT-II-32 (109 multiplies).** X_2p = DCT-II_(N/2)(x_k + x_(N-1-k))_p and
//!   X_(2p+1) = DCT-IV_(N/2)(x_k - x_(N-1-k))_p, recursively from N = 32 down to the 2-point
//!   DCT-II [x_0 + x_1, (x_0 - x_1)/sqrt(2)]. The DCT-IV of N points,
//!   y_j = sum_k u_k cos(pi (2j + 1)(2k + 1)/(4N)), runs through an N/2-point complex DFT as in
//!   `l3::hybrid`: z_n = (u_2n + i u_(N-1-2n)) e^(-i pi n/N), Z = DFT(z), then
//!   Z_m e^(-i pi (4m + 1)/(4N)) = y_2m - i y_(N-1-2m). The 8-point DFT is radix 2 over two
//!   4-point DFTs (W8^2 = -i; W8^1 and W8^3 cost one 1/sqrt(2) product per part).
//!
//! Number formats: S (Q26) is rounded to Q24 for the DCT; X leaves it in Q24 and is kept rounded
//! to Q22 (i32); D is Q16 and exact. Each output sums its 16 X D products in an i32, each cut to
//! Q22 (2^7 per PCM LSB), and is rounded to PCM (halves up) and saturated. The 12 factors of an
//! output outside m = 3 and 4 fit 16 bits, so their products are the ARM1176's one-cycle
//! `smlawb`/`smlawt`; the other 4 take the two-cycle `smmla`, against three for the exact 64-bit
//! `smlal`. `taps` proves at compile time that no sum can overflow.
//!
//! Every value in the DCT graph is a linear form of its inputs with an L1 norm of at most 32
//! (test `dct_graph_is_dct2_within_headroom`), so DCT inputs of at most 2^25 (2.0) keep every
//! i32 below 2^30 plus rounding. A slot with some |S| >= 2.0 is shifted right by the extra bits
//! before the DCT and its X shifted back, saturating at i32; |X| reaches 128 (the limit of both
//! Q24 and Q22 as kept) only when the slot's |S| sum to 128.
use core::ops::{Add, Neg, Sub};

use crate::fixed::mulh;
use crate::tables::window::{D, POST2, POST4, POST8, POST16, PRE4, PRE8, PRE16, SQRT1_2};

/// Synthesis state of one channel: X_0..X_31 (Q22) of the last 16 slots, each written to rows r
/// and r + 16 so that the 16 newest are always rows `pos..pos + 16`, newest first. All zero is
/// a valid, freshly reset state.
#[repr(C)]
pub struct Synth {
    x: [[i32; 32]; 32],
    pos: u32,
}

/// Ruling R21: one channel's synthesis state fits 4,352 bytes.
const _: () = assert!(core::mem::size_of::<Synth>() <= 4352);

/// Magnitude bits of a DCT input below 2.0 in Q26; a slot with more is shifted right.
const DCT_INPUT_BITS: u32 = 27;

impl Synth {
    /// A freshly reset synthesis (all zero).
    #[optimize(size)]
    pub const fn new() -> Self {
        Synth {
            x: [[0; 32]; 32],
            pos: 0,
        }
    }

    /// Clear the history: the next slots start from silence.
    #[optimize(size)]
    pub fn reset(&mut self) {
        self.x.as_flattened_mut().fill(0);
        self.pos = 0;
    }

    /// One time slot: the subband samples `s` (Q26, frequency inversion applied) to PCM in
    /// `pcm[0]`, `pcm[stride]`, ..., `pcm[31 * stride]`, rounded to nearest (halves up) and
    /// saturated. A `stride` of 0 or a `pcm` of fewer than 31 x `stride` + 1 samples is refused
    /// (ruling R24): nothing is written and the state is unchanged. Never panics.
    ///
    /// Not inlined: at opt-level "s" the decoder inlined it, and its buffers and spills stayed
    /// in the caller's frame below the IMDCT's i64 path, past SPEC T7's 2,048 bytes (2,104).
    #[inline(never)]
    pub fn slot(&mut self, s: &[i32; 32], pcm: &mut [i16], stride: usize) {
        if stride == 0 || !stride.checked_mul(31).is_some_and(|n| n < pcm.len()) {
            return;
        }
        match stride {
            1 => self.slot_into::<1>(s, pcm),
            2 => self.slot_into::<2>(s, pcm),
            _ => self.slot_strided(s, pcm, stride),
        }
    }

    #[cold]
    #[inline(never)]
    #[optimize(size)]
    fn slot_strided(&mut self, s: &[i32; 32], pcm: &mut [i16], stride: usize) {
        let mut out = [0i16; 32];
        self.slot_into::<1>(s, &mut out);
        for (p, &v) in pcm.iter_mut().step_by(stride).zip(&out) {
            *p = v;
        }
    }

    /// `slot` with a stride of N, for a `pcm` of at least 31 N + 1 samples. The constant stride
    /// lets every store go unchecked (its index is provably below 31 N + 1) and unconditional:
    /// with a checked store, the compiler moved each sum into the store's branch and spilled
    /// the history values both sums share (about 10% slower on ARM1176).
    fn slot_into<const N: usize>(&mut self, s: &[i32; 32], pcm: &mut [i16]) {
        let Some(pcm) = pcm.get_mut(..31 * N + 1) else {
            return;
        };
        self.slot_unrounded(s, |j, acc| pcm[(j & 31) * N] = to_pcm(acc));
    }

    /// `slot` before rounding: `emit(j, acc)` once for each output j < 32, with acc in Q22
    /// (2^7 per PCM LSB), not clamped.
    pub(crate) fn slot_unrounded(&mut self, s: &[i32; 32], mut emit: impl FnMut(usize, i32)) {
        let pos = (self.pos.wrapping_sub(1) & 15) as usize;
        self.pos = pos as u32;
        let (new, copy) = self.x.split_at_mut(16);
        dct32_q22(s, &mut new[pos]);
        copy_row(&mut copy[pos], &new[pos]);
        // Pairs of slots (2m old, 2m + 1 old); there are always 8.
        let (ages, _) = self.x[pos..pos + 16].as_chunks::<2>();
        let Some(ages) = ages.first_chunk() else {
            return;
        };
        // Out of line for out_0 and out_16: with `&W[0][0]` / `&W[0][1]` inlined as compile-time
        // constants, LLVM constant-folds `mulwb`/`mulwt` into 8-instruction `umull` sequences
        // instead of 1-cycle `smlawb`/`smlawt`.
        emit(0, window_sum_cold_taps(ages, [16, 16], 8, &W[0][0]));
        // X_0, not X_16, of the odd slots; the even ones have no part in out_16.
        emit(16, window_sum_cold_taps(ages, [16, 0], 4, &W[0][1]));
        // Iterating over `W` instead costs 8% more instructions in `slot` on ARM1176.
        #[allow(clippy::needless_range_loop)]
        for j in 1..16 {
            let at = [16 + j, 16 - j];
            emit(j, window_sum(ages, at, 8, &W[j][0]));
            emit(32 - j, window_sum(ages, at, 8, &W[j][1]));
        }
    }
}

impl Default for Synth {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(never)]
fn window_sum_cold_taps(x: &[[[i32; 32]; 2]; 8], at: [usize; 2], bias: i32, w: &Taps) -> i32 {
    window_sum(x, at, bias, w)
}

/// sum_m a_m A_m + b_m B_m (module docs) in Q22 for the factors `w`, with a_m and b_m at
/// X_f and X_g. Each product is cut down to Q22, by half a unit on average: `bias` is
/// half the number of products that are not 0. One sum at a time: with both of a pair's sums in
/// one loop the compiler spills the history values they share (6% more estimated cycles).
#[inline(always)]
fn window_sum(x: &[[[i32; 32]; 2]; 8], [f, g]: [usize; 2], bias: i32, w: &Taps) -> i32 {
    let (f, g) = (f & 31, g & 31); // both < 32 always: no bounds check, no panic path
    let side = |m: usize, ab: i32| mulwb(x[m][0][f], ab) + mulwt(x[m][1][g], ab);
    // X back in Q24 (it was an i32 there) and the factor in Q30.
    let mid = |m: usize, [a, b]: [i32; 2]| mulh(x[m][0][f] << 2, a) + mulh(x[m][1][g] << 2, b);
    bias + side(0, w.side[0])
        + side(1, w.side[1])
        + side(2, w.side[2])
        + mid(3, w.mid[0])
        + mid(4, w.mid[1])
        + side(5, w.side[3])
        + side(6, w.side[4])
        + side(7, w.side[5])
}

/// floor(x h / 2^16) for h the signed low half of `p` (ARMv6 `smulwb`, `smlawb`).
#[inline(always)]
fn mulwb(x: i32, p: i32) -> i32 {
    ((x as i64 * p as i16 as i64) >> 16) as i32
}

/// `mulwb` for the high half of `p` (`smulwt`, `smlawt`).
#[inline(always)]
fn mulwt(x: i32, p: i32) -> i32 {
    ((x as i64 * (p >> 16) as i64) >> 16) as i32
}

/// The 16 window factors of one output, signs folded in (module docs): A_m multiplies a_m and
/// B_m multiplies b_m.
struct Taps {
    /// B_m << 16 | A_m (Q16, 16 bits each) for m = 0, 1, 2, 5, 6, 7.
    side: [i32; 6],
    /// [A_m, B_m] in Q30 for m = 3 and 4, where some |D| need 18 bits.
    mid: [[i32; 2]; 2],
}

/// `W[j]` holds the factors of out_j and out_(32-j), for j = 0 those of out_0 and out_16.
static W: [[Taps; 2]; 16] = {
    let mut w = [const { [taps(0), taps(16)] }; 16];
    let mut j = 1;
    while j < 16 {
        w[j] = [taps(j), taps(32 - j)];
        j += 1;
    }
    w
};

/// The factors of out_o, o < 32: A_m = D_(64m+o) (o < 16), 0 (o = 16) or -D_(64m+o), and
/// B_m = -D_(64m+32+o).
const fn taps(o: usize) -> Taps {
    let (mut side, mut mid) = ([0; 6], [[0; 2]; 2]);
    let (mut sum, mut m) = (0i64, 0);
    while m < 8 {
        let d = D[64 * m + o];
        let a = if o < 16 { d } else { -d * (o > 16) as i32 };
        let b = -D[64 * m + 32 + o];
        if m == 3 || m == 4 {
            assert!(a.abs() < 1 << 17 && b.abs() < 1 << 17);
            mid[m - 3] = [a << 14, b << 14];
        } else {
            assert!(a as i16 as i32 == a && b as i16 as i32 == b);
            side[if m < 3 { m } else { m - 2 }] = b << 16 | a & 0xffff;
        }
        sum += a.abs() as i64 + b.abs() as i64;
        m += 1;
    }
    // |X| <= 2^29 in Q22. 88: one unit for each cut, `bias`, and the half LSB `to_pcm` adds.
    assert!((sum << (29 - 16)) + 88 <= i32::MAX as i64);
    Taps { side, mid }
}

/// Q22 (2^7 per LSB) to PCM: rounded to nearest, halves up, saturated, for every window sum
/// (`taps` leaves room for the half LSB).
fn to_pcm(acc: i32) -> i16 {
    ((acc + 64) >> 7).clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

#[inline(always)]
fn scale_in(v: i32, sh1: u32) -> i32 {
    ((v >> sh1) + 1) >> 1
}

/// `scale_in(v, 1)` for the unshifted fast path (`|v| < 2^27`).
#[inline(always)]
fn scale_in_0(v: i32) -> i32 {
    (v + 2) >> 2
}

#[inline(always)]
fn q22(v: i32) -> i32 {
    v.saturating_add(2) >> 2
}

/// `q22(v)` for the unshifted fast path (`|v| <= 2^30 + rounding`).
#[inline(always)]
fn q22_fast(v: i32) -> i32 {
    v.wrapping_add(2) >> 2
}

/// Straight-line OR of `v ^ (v >> 31)` across all 32 inputs. Out of line so `s` does not stay
/// live and spill inside `dct32_q22`.
#[inline(never)]
fn scan_mag32(s: &[i32; 32]) -> u32 {
    macro_rules! mag4 {
        ($i:expr) => {{
            let (a, b, c, d) = (s[$i], s[$i + 1], s[$i + 2], s[$i + 3]);
            (a ^ (a >> 31)) as u32
                | (b ^ (b >> 31)) as u32
                | (c ^ (c >> 31)) as u32
                | (d ^ (d >> 31)) as u32
        }};
    }
    mag4!(0) | mag4!(4) | mag4!(8) | mag4!(12) | mag4!(16) | mag4!(20) | mag4!(24) | mag4!(28)
}

/// X_n = sum_k S_k cos(n (2k + 1) pi/64), n < 32: S in Q26 directly to `x` in Q22 (Q24 rounded
/// halves up and shifted right by 2), saturated.
fn dct32_q22(s: &[i32; 32], x: &mut [i32; 32]) {
    let m = scan_mag32(s);
    if m == 0 {
        *x = [0; 32];
        return;
    }
    if m >= (1 << DCT_INPUT_BITS) {
        dct32_q22_shifted(s, x, m);
        return;
    }
    let (mut g2, mut h2, mut h) = ([0i32; 8], [0i32; 8], [0i32; 16]);
    macro_rules! gh0 {
        ($k:expr) => {{
            let a = scale_in_0(s[$k]);
            let b = scale_in_0(s[31 - $k]);
            let gk = a + b;
            h[$k] = a - b;
            let c = scale_in_0(s[15 - $k]);
            let d = scale_in_0(s[16 + $k]);
            let g15k = c + d;
            h[15 - $k] = c - d;
            g2[$k] = gk + g15k;
            h2[$k] = gk - g15k;
        }};
    }
    gh0!(0);
    gh0!(1);
    gh0!(2);
    gh0!(3);
    gh0!(4);
    gh0!(5);
    gh0!(6);
    gh0!(7);
    dct2_16_q22(&g2, &h2, x);
    let eo = dct4_16_pre(&h);
    dct4_16_post(&eo, x);
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn dct32_q22_shifted(s: &[i32; 32], x: &mut [i32; 32], m: u32) {
    let bits = 32 - m.leading_zeros();
    let shift = bits.saturating_sub(DCT_INPUT_BITS);
    let sh1 = shift + 1;
    let (mut g, mut h) = ([0i32; 16], [0i32; 16]);
    let (lo, hi) = s.split_at(16);
    for (((gk, hk), &ak), &bk) in g
        .iter_mut()
        .zip(h.iter_mut())
        .zip(lo.iter())
        .zip(hi.iter().rev())
    {
        let a = scale_in(ak, sh1);
        let b = scale_in(bk, sh1);
        *gk = a + b;
        *hk = a - b;
    }
    // Even outputs: DCT-II-16 of g stored at x[2*idx].
    let (mut g2, mut h2) = ([0i32; 8], [0i32; 8]);
    let (glo, ghi) = g.split_at(8);
    for (((gk, hk), &ak), &bk) in g2
        .iter_mut()
        .zip(h2.iter_mut())
        .zip(glo.iter())
        .zip(ghi.iter().rev())
    {
        *gk = ak + bk;
        *hk = ak - bk;
    }
    let e2 = dct2_8(&g2);
    for (k, &v) in e2.iter().enumerate() {
        if let Some(o) = x.get_mut(4 * k) {
            *o = v;
        }
    }
    let mut z8 = [(h2[0], h2[7]); 4];
    for (k, r) in PRE8.iter().enumerate() {
        let j = (2 * k + 2).min(7);
        z8[k + 1] = i32::rot(h2[j], h2[7 - j], *r);
    }
    dft4(&mut z8);
    for (m, (&(zr, zi), r)) in z8.iter().zip(POST8.iter()).enumerate() {
        let (rm, im) = i32::rot(zr, zi, *r);
        if let Some(o) = x.get_mut(8 * m + 2) {
            *o = rm;
        }
        if let Some(o) = x.get_mut(30 - 8 * m) {
            *o = -im;
        }
    }
    // Odd outputs: DCT-IV-16 of h stored at x[2*idx + 1].
    let mut e = [(h[0], h[15]); 4];
    for k in 0..3 {
        let j = 4 * (k + 1);
        e[k + 1] = i32::rot(h[j], h[15 - j], PRE16[2 * k + 1]);
    }
    let mut o = [(0, 0); 4];
    for k in 0..4 {
        let j = 4 * k + 2;
        o[k] = i32::rot(h[j], h[15 - j], PRE16[2 * k]);
    }
    dft4(&mut e);
    dft4(&mut o);
    for k in 0..4 {
        let ok = match k {
            0 => o[0],
            1 => {
                let (a, b) = o[1];
                ((a + b).mul_sqrt1_2(), (b - a).mul_sqrt1_2())
            }
            2 => {
                let (a, b) = o[2];
                (b, -a)
            }
            _ => {
                let (a, b) = o[3];
                ((b - a).mul_sqrt1_2(), -(a + b).mul_sqrt1_2())
            }
        };
        let (rk, ik) = i32::rot(e[k].0 + ok.0, e[k].1 + ok.1, POST16[k]);
        if let Some(out) = x.get_mut(4 * k + 1) {
            *out = rk;
        }
        if let Some(out) = x.get_mut(31 - 4 * k) {
            *out = -ik;
        }
        let (rk4, ik4) = i32::rot(e[k].0 - ok.0, e[k].1 - ok.1, POST16[k + 4]);
        if let Some(out) = x.get_mut(4 * (k + 4) + 1) {
            *out = rk4;
        }
        if let Some(out) = x.get_mut(31 - 4 * (k + 4)) {
            *out = -ik4;
        }
    }
    saturate_shifted_q22(x, shift);
}

/// Even outputs of the unshifted Q22 DCT-32: DCT-II-16 from pre-split `g` (even-even) and
/// `h` (even-odd) written directly to `out[2 * idx]`. Splitting `g`/`h` in `dct32_q22` lets
/// `dct2_8` finish `out[0,4,...,28]` before `h` is even loaded, avoiding 16 input spills.
#[inline(never)]
fn dct2_16_q22(g: &[i32; 8], h: &[i32; 8], out: &mut [i32; 32]) {
    let e = dct2_8(g);
    out[0] = q22_fast(e[0]);
    out[4] = q22_fast(e[1]);
    out[8] = q22_fast(e[2]);
    out[12] = q22_fast(e[3]);
    out[16] = q22_fast(e[4]);
    out[20] = q22_fast(e[5]);
    out[24] = q22_fast(e[6]);
    out[28] = q22_fast(e[7]);
    let mut z = [
        (h[0], h[7]),
        i32::rot(h[2], h[5], PRE8[0]),
        i32::rot(h[4], h[3], PRE8[1]),
        i32::rot(h[6], h[1], PRE8[2]),
    ];
    dft4(&mut z);
    let (r0, i0) = i32::rot(z[0].0, z[0].1, POST8[0]);
    out[2] = q22_fast(r0);
    out[30] = q22_fast(-i0);
    let (r1, i1) = i32::rot(z[1].0, z[1].1, POST8[1]);
    out[10] = q22_fast(r1);
    out[22] = q22_fast(-i1);
    let (r2, i2) = i32::rot(z[2].0, z[2].1, POST8[2]);
    out[18] = q22_fast(r2);
    out[14] = q22_fast(-i2);
    let (r3, i3) = i32::rot(z[3].0, z[3].1, POST8[3]);
    out[26] = q22_fast(r3);
    out[6] = q22_fast(-i3);
}

/// First half of DCT-IV-16: pre-rotations, split radix-2 4-point DFTs, and W8 twiddles.
/// Writing `eo[0..4]` before building `o` lets each half stay mostly in registers without
/// spilling all 16 inputs of `h`.
#[inline(never)]
fn dct4_16_pre(h: &[i32; 16]) -> [Cx<i32>; 8] {
    let mut eo = [(0, 0); 8];
    let mut e = [
        (h[0], h[15]),
        i32::rot(h[4], h[11], PRE16[1]),
        i32::rot(h[8], h[7], PRE16[3]),
        i32::rot(h[12], h[3], PRE16[5]),
    ];
    dft4(&mut e);
    eo[0] = e[0];
    eo[1] = e[1];
    eo[2] = e[2];
    eo[3] = e[3];
    let mut o = [
        i32::rot(h[2], h[13], PRE16[0]),
        i32::rot(h[6], h[9], PRE16[2]),
        i32::rot(h[10], h[5], PRE16[4]),
        i32::rot(h[14], h[1], PRE16[6]),
    ];
    dft4(&mut o);
    eo[4] = o[0];
    let (a, b) = o[1];
    eo[5] = ((a + b).mul_sqrt1_2(), (b - a).mul_sqrt1_2());
    let (a, b) = o[2];
    eo[6] = (b, -a);
    let (a, b) = o[3];
    eo[7] = ((b - a).mul_sqrt1_2(), -(a + b).mul_sqrt1_2());
    eo
}

/// Second half of DCT-IV-16: radix-2 combine + post-rotations written directly to odd Q22 outputs.
#[inline(never)]
fn dct4_16_post(eo: &[Cx<i32>; 8], out: &mut [i32; 32]) {
    macro_rules! emit_pair {
        ($k:expr) => {{
            let (ek, ok) = (eo[$k], eo[$k + 4]);
            let (rk, ik) = i32::rot(ek.0 + ok.0, ek.1 + ok.1, POST16[$k]);
            out[4 * $k + 1] = q22_fast(rk);
            out[31 - 4 * $k] = q22_fast(-ik);
            let (rk4, ik4) = i32::rot(ek.0 - ok.0, ek.1 - ok.1, POST16[$k + 4]);
            out[4 * ($k + 4) + 1] = q22_fast(rk4);
            out[31 - 4 * ($k + 4)] = q22_fast(-ik4);
        }};
    }
    emit_pair!(0);
    emit_pair!(1);
    emit_pair!(2);
    emit_pair!(3);
}

#[cold]
#[inline(never)]
#[optimize(size)]
fn saturate_shifted_q22(x: &mut [i32; 32], shift: u32) {
    for x in x.iter_mut() {
        let v = ((*x as i64) << shift).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        *x = q22(v);
    }
}

/// X_n = sum_k S_k cos(n (2k + 1) pi/64), n < 32: S in Q26 to `x` in Q24, saturated (tests).
#[cfg(test)]
fn dct32(s: &[i32; 32], x: &mut [i32; 32]) {
    let m = scan_mag32(s);
    if m == 0 {
        *x = [0; 32];
        return;
    }
    let bits = 32 - m.leading_zeros();
    let shift = bits.saturating_sub(DCT_INPUT_BITS);
    let sh1 = shift + 1;
    let g: [i32; 16] = core::array::from_fn(|k| scale_in(s[k], sh1) + scale_in(s[31 - k], sh1));
    let h: [i32; 16] = core::array::from_fn(|k| scale_in(s[k], sh1) - scale_in(s[31 - k], sh1));
    dct2_32_from_gh(&g, &h, x);
    if shift != 0 {
        saturate_shifted(x, shift);
    }
}

#[cfg(test)]
#[cold]
#[inline(never)]
#[optimize(size)]
fn saturate_shifted(x: &mut [i32; 32], shift: u32) {
    for x in x.iter_mut() {
        *x = ((*x as i64) << shift).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    }
}

/// `dst = src` in two 64-byte halves, which compile to inline load/store-multiples rather
/// than a call to a word-by-word memcpy.
fn copy_row(dst: &mut [i32; 32], src: &[i32; 32]) {
    let (d0, d1) = dst.split_at_mut(16);
    let (s0, s1) = src.split_at(16);
    d0.copy_from_slice(s0);
    d1.copy_from_slice(s1);
}

/// Arithmetic of the DCT graph: `i32` in the decoder (Q24 values, Q31 constants, products by
/// `mulh`); the tests run the same graph on linear forms.
trait Lane: Copy + Add<Output = Self> + Sub<Output = Self> + Neg<Output = Self> {
    /// (a + ib) e^(-it) for r = [cos t, sin t] in Q31.
    fn rot(a: Self, b: Self, r: [i32; 2]) -> (Self, Self);
    /// self / sqrt(2).
    fn mul_sqrt1_2(self) -> Self;
}

impl Lane for i32 {
    fn rot(a: i32, b: i32, [c, s]: [i32; 2]) -> (i32, i32) {
        (2 * (mulh(a, c) + mulh(b, s)), 2 * (mulh(b, c) - mulh(a, s)))
    }
    fn mul_sqrt1_2(self) -> i32 {
        2 * mulh(self, SQRT1_2)
    }
}

/// A complex value (re, im).
type Cx<L> = (L, L);

/// DCT-II X_n = sum_k x_k cos(pi n (2k + 1)/(2N)) of N = 32, 16, 8, 4, 2 points (module docs),
/// written straight-line so `-s` emits no internal loops or scatter buffers (tests).
#[cfg(test)]
fn dct2_32_from_gh<L: Lane>(g: &[L; 16], h: &[L; 16], out: &mut [L; 32]) {
    let e = dct2_16(g);
    let mut z = [
        (h[0], h[15]),
        L::rot(h[2], h[13], PRE16[0]),
        L::rot(h[4], h[11], PRE16[1]),
        L::rot(h[6], h[9], PRE16[2]),
        L::rot(h[8], h[7], PRE16[3]),
        L::rot(h[10], h[5], PRE16[4]),
        L::rot(h[12], h[3], PRE16[5]),
        L::rot(h[14], h[1], PRE16[6]),
    ];
    dft8(&mut z);
    let (r0, i0) = L::rot(z[0].0, z[0].1, POST16[0]);
    let (r1, i1) = L::rot(z[1].0, z[1].1, POST16[1]);
    let (r2, i2) = L::rot(z[2].0, z[2].1, POST16[2]);
    let (r3, i3) = L::rot(z[3].0, z[3].1, POST16[3]);
    let (r4, i4) = L::rot(z[4].0, z[4].1, POST16[4]);
    let (r5, i5) = L::rot(z[5].0, z[5].1, POST16[5]);
    let (r6, i6) = L::rot(z[6].0, z[6].1, POST16[6]);
    let (r7, i7) = L::rot(z[7].0, z[7].1, POST16[7]);
    out[0] = e[0];
    out[1] = r0;
    out[2] = e[1];
    out[3] = -i7;
    out[4] = e[2];
    out[5] = r1;
    out[6] = e[3];
    out[7] = -i6;
    out[8] = e[4];
    out[9] = r2;
    out[10] = e[5];
    out[11] = -i5;
    out[12] = e[6];
    out[13] = r3;
    out[14] = e[7];
    out[15] = -i4;
    out[16] = e[8];
    out[17] = r4;
    out[18] = e[9];
    out[19] = -i3;
    out[20] = e[10];
    out[21] = r5;
    out[22] = e[11];
    out[23] = -i2;
    out[24] = e[12];
    out[25] = r6;
    out[26] = e[13];
    out[27] = -i1;
    out[28] = e[14];
    out[29] = r7;
    out[30] = e[15];
    out[31] = -i0;
}

#[cfg(test)]
fn dct2_32<L: Lane>(x: &[L; 32]) -> [L; 32] {
    let g: [L; 16] = core::array::from_fn(|k| x[k] + x[31 - k]);
    let h: [L; 16] = core::array::from_fn(|k| x[k] - x[31 - k]);
    let mut out = *x;
    dct2_32_from_gh(&g, &h, &mut out);
    out
}

#[cfg(test)]
fn dct2_16<L: Lane>(x: &[L; 16]) -> [L; 16] {
    let g = [
        x[0] + x[15],
        x[1] + x[14],
        x[2] + x[13],
        x[3] + x[12],
        x[4] + x[11],
        x[5] + x[10],
        x[6] + x[9],
        x[7] + x[8],
    ];
    let h = [
        x[0] - x[15],
        x[1] - x[14],
        x[2] - x[13],
        x[3] - x[12],
        x[4] - x[11],
        x[5] - x[10],
        x[6] - x[9],
        x[7] - x[8],
    ];
    let e = dct2_8(&g);
    let mut z = [
        (h[0], h[7]),
        L::rot(h[2], h[5], PRE8[0]),
        L::rot(h[4], h[3], PRE8[1]),
        L::rot(h[6], h[1], PRE8[2]),
    ];
    dft4(&mut z);
    let (r0, i0) = L::rot(z[0].0, z[0].1, POST8[0]);
    let (r1, i1) = L::rot(z[1].0, z[1].1, POST8[1]);
    let (r2, i2) = L::rot(z[2].0, z[2].1, POST8[2]);
    let (r3, i3) = L::rot(z[3].0, z[3].1, POST8[3]);
    [
        e[0], r0, e[1], -i3, e[2], r1, e[3], -i2, e[4], r2, e[5], -i1, e[6], r3, e[7], -i0,
    ]
}

#[inline(always)]
fn dct2_8<L: Lane>(x: &[L; 8]) -> [L; 8] {
    let [x0, x1, x2, x3, x4, x5, x6, x7] = *x;
    let [e0, e1, e2, e3] = dct2_4(&[x0 + x7, x1 + x6, x2 + x5, x3 + x4]);
    let (u0, u1, u2, u3) = (x0 - x7, x1 - x6, x2 - x5, x3 - x4);
    let a = (u0, u3);
    let b = L::rot(u2, u1, PRE4[0]);
    let (p0, p1) = L::rot(a.0 + b.0, a.1 + b.1, POST4[0]);
    let (q0, q1) = L::rot(a.0 - b.0, a.1 - b.1, POST4[1]);
    [e0, p0, e1, -q1, e2, q0, e3, -p1]
}

#[inline(always)]
fn dct2_4<L: Lane>(x: &[L; 4]) -> [L; 4] {
    let [x0, x1, x2, x3] = *x;
    let [e0, e1] = dct2_2(&[x0 + x3, x1 + x2]);
    let (o0, o1) = L::rot(x0 - x3, x1 - x2, POST2[0]);
    [e0, o0, e1, -o1]
}

#[inline(always)]
fn dct2_2<L: Lane>(x: &[L; 2]) -> [L; 2] {
    [x[0] + x[1], (x[0] - x[1]).mul_sqrt1_2()]
}

/// 4-point DFT X_m = sum_n z_n e^(-2 pi i nm/4).
fn dft4<L: Lane>(z: &mut [Cx<L>; 4]) {
    let [a, b, c, d] = *z;
    let (t0, t1) = ((a.0 + c.0, a.1 + c.1), (a.0 - c.0, a.1 - c.1));
    // t3 = (b - d) (-i).
    let (t2, t3) = ((b.0 + d.0, b.1 + d.1), (b.1 - d.1, d.0 - b.0));
    *z = [
        (t0.0 + t2.0, t0.1 + t2.1),
        (t1.0 + t3.0, t1.1 + t3.1),
        (t0.0 - t2.0, t0.1 - t2.1),
        (t1.0 - t3.0, t1.1 - t3.1),
    ];
}

/// 8-point DFT: radix 2 over the 4-point DFTs of the even and the odd inputs.
#[cfg(test)]
fn dft8<L: Lane>(z: &mut [Cx<L>; 8]) {
    let mut e = [z[0], z[2], z[4], z[6]];
    let mut o = [z[1], z[3], z[5], z[7]];
    dft4(&mut e);
    dft4(&mut o);
    // o_m W8^m: W8^1 = (1 - i)/sqrt(2), W8^2 = -i, W8^3 = -(1 + i)/sqrt(2).
    let (a, b) = o[1];
    o[1] = ((a + b).mul_sqrt1_2(), (b - a).mul_sqrt1_2());
    let (a, b) = o[2];
    o[2] = (b, -a);
    let (a, b) = o[3];
    o[3] = ((b - a).mul_sqrt1_2(), -(a + b).mul_sqrt1_2());
    *z = [
        (e[0].0 + o[0].0, e[0].1 + o[0].1),
        (e[1].0 + o[1].0, e[1].1 + o[1].1),
        (e[2].0 + o[2].0, e[2].1 + o[2].1),
        (e[3].0 + o[3].0, e[3].1 + o[3].1),
        (e[0].0 - o[0].0, e[0].1 - o[0].1),
        (e[1].0 - o[1].0, e[1].1 - o[1].1),
        (e[2].0 - o[2].0, e[2].1 - o[2].1),
        (e[3].0 - o[3].0, e[3].1 - o[3].1),
    ];
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::array::from_fn;
    use core::f64::consts::PI;

    /// Q26 full scale (1.0).
    const ONE: i32 = 1 << 26;

    /// Deterministic xorshift.
    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
        /// Uniform in (-bound, bound), bound <= 2^30.
        fn signed(&mut self, bound: i32) -> i32 {
            (self.next() % (2 * bound as u32 - 1)) as i32 - (bound - 1)
        }
    }

    /// Annex A.2 (Figure A.2) for one channel in f64 with the decoder's D, as in
    /// `tests/synth.rs`: outputs in LSB (full scale x 32768), unrounded.
    struct Model {
        v: [f64; 1024],
        n: [[f64; 32]; 64],
    }

    impl Model {
        fn new() -> Self {
            let n =
                from_fn(|i| from_fn(|k| ((16 + i) as f64 * (2 * k + 1) as f64 * PI / 64.0).cos()));
            Model { v: [0.0; 1024], n }
        }

        fn slot(&mut self, s: &[i32; 32]) -> [f64; 32] {
            let s = s.map(|x| x as f64 / ONE as f64);
            self.v.copy_within(0..960, 64);
            for i in 0..64 {
                self.v[i] = (0..32).map(|k| self.n[i][k] * s[k]).sum();
            }
            let mut u = [0.0; 512];
            for i in 0..8 {
                for j in 0..32 {
                    u[64 * i + j] = self.v[128 * i + j];
                    u[64 * i + 32 + j] = self.v[128 * i + 96 + j];
                }
            }
            from_fn(|j| {
                let sum: f64 = (0..16).map(|i| u[j + 32 * i] * D[j + 32 * i] as f64).sum();
                sum / 65536.0 * 32768.0
            })
        }
    }

    /// SPEC 5 (ruling R20): before rounding, RMS <= 0.02 LSB and max <= 0.1 LSB against f64
    /// Annex A with the same D, over random slots with |S| <= 1.0; every tenth slot is all
    /// +-1.0 exactly. `slot` rounds exactly these values.
    #[test]
    fn pre_rounding_error_within_spec() {
        let (mut synth, mut model, mut rng) = (Synth::new(), Model::new(), Rng(0x2545_F491));
        let (mut n, mut sum2, mut max) = (0usize, 0.0f64, 0.0f64);
        for t in 0..10_000 {
            let s: [i32; 32] = from_fn(|_| match t % 10 {
                9 if rng.next() & 1 == 0 => ONE,
                9 => -ONE,
                _ => rng.signed(ONE),
            });
            let exact = model.slot(&s);
            let mut seen = 0u32;
            synth.slot_unrounded(&s, |j, acc| {
                let d = acc as f64 / 128.0 - exact[j];
                sum2 += d * d;
                max = max.max(d.abs());
                n += 1;
                seen |= 1 << j;
            });
            assert_eq!(seen, u32::MAX, "slot {t}: every output once");
        }
        assert_eq!(n, 32 * 10_000);
        let rms = (sum2 / n as f64).sqrt();
        std::println!("pre-rounding error: RMS {rms:.5} LSB, max {max:.5} LSB over {n} samples");
        assert!(rms <= 0.02 && max <= 0.1, "RMS {rms}, max {max}");
    }

    /// Every output reads its own two X of each pair of slots with its own factors, also for the
    /// loudest history the state can hold (X at the limits, signed to push the sum furthest): the
    /// i32 sum is within its 16 cuts of the exact one, so it neither wraps nor mixes up a column.
    #[test]
    fn window_sums_match_the_exact_sum_at_the_limits() {
        for o in 0..32 {
            let j = if o <= 16 { o } else { 32 - o };
            let (at, bias, w) = match o {
                0 => ([16, 16], 8, &W[0][0]),
                16 => ([16, 0], 4, &W[0][1]),
                _ => ([16 + j, 16 - j], 8, &W[j][(o > 16) as usize]),
            };
            for sign in [1, -1] {
                // Columns other than the two of this output hold the opposite limit.
                let (mut x, mut exact) = ([[[0i32; 32]; 2]; 8], 0i64);
                for (m, x) in x.iter_mut().enumerate() {
                    // X_32 = 0: out_16 has no a_m.
                    let a =
                        [D[64 * m + o], 0, -D[64 * m + o]][(o >= 16) as usize + (o > 16) as usize];
                    for (x, (n, d)) in x
                        .iter_mut()
                        .zip([(16 + j, a), (16 - j, -D[64 * m + 32 + o])])
                    {
                        let limit = if sign * d >= 0 {
                            (1 << 29) - 1
                        } else {
                            -(1 << 29)
                        };
                        *x = [-limit; 32];
                        if n < 32 {
                            x[n] = limit;
                        }
                        exact += limit as i64 * d as i64;
                    }
                }
                let got = window_sum(&x, at, bias, w) as f64;
                let exact = exact as f64 / 65536.0;
                assert!((got - exact).abs() <= 8.0, "out_{o}: {got}, exact {exact}");
            }
        }
    }

    /// SPEC 4.4: halves round up, and PCM saturates.
    #[test]
    fn to_pcm_rounds_halves_up_and_saturates() {
        let lsb = 1 << 7;
        for (acc, want) in [
            (lsb / 2, 1),
            (lsb / 2 - 1, 0),
            (-lsb / 2, 0),
            (-lsb / 2 - 1, -1),
            (3 * lsb / 2, 2),
            (-3 * lsb / 2, -1),
            (32767 * lsb + lsb / 2, 32767),
            (-32768 * lsb - lsb / 2, -32768),
            (i32::MAX - 64, 32767),
            (i32::MIN, -32768),
        ] {
            assert_eq!(to_pcm(acc), want, "acc {acc}");
        }
    }

    /// X saturates instead of wrapping: S all at a Q26 limit (+-32.0) gives X_0 = +-1024, beyond
    /// Q24, which clamps; the other X_n are exactly 0.
    #[test]
    fn dct32_saturates() {
        for (v, want) in [(i32::MAX, i32::MAX), (i32::MIN, i32::MIN)] {
            let mut x = [1; 32];
            dct32(&[v; 32], &mut x);
            assert_eq!(x[0], want);
            assert_eq!(x[1..], [0; 31]);
        }
    }

    #[test]
    fn dct32_q22_bit_identical_to_dct32() {
        let mut rng = Rng(0x9E37_79B9);
        let check = |s: &[i32; 32]| {
            let (mut ref_x, mut got) = ([0i32; 32], [0i32; 32]);
            dct32(s, &mut ref_x);
            dct32_q22(s, &mut got);
            assert_eq!(got, ref_x.map(q22));
        };
        check(&[0; 32]);
        check(&[i32::MAX; 32]);
        check(&[i32::MIN; 32]);
        check(&[-1; 32]);
        check(&[(1 << DCT_INPUT_BITS) - 1; 32]);
        check(&[-(1 << DCT_INPUT_BITS); 32]);
        check(&[1 << DCT_INPUT_BITS; 32]);
        for _ in 0..500 {
            let s: [i32; 32] = from_fn(|_| rng.signed(1 << DCT_INPUT_BITS));
            check(&s);
        }
        for _ in 0..200 {
            let s: [i32; 32] = from_fn(|_| rng.signed(1 << 30));
            check(&s);
        }
    }

    /// A linear form in the 32 DCT inputs; each one the graph makes has its L1 norm checked.
    #[derive(Clone, Copy)]
    struct Lin([f64; 32]);

    /// The largest L1 norm in the DCT-32 graph (X_0 = sum_k x_k reaches it).
    const L1_MAX: f64 = 32.0;

    impl Lin {
        fn new(c: [f64; 32]) -> Lin {
            let l1: f64 = c.iter().map(|v| v.abs()).sum();
            assert!(l1 <= L1_MAX + 1e-9, "L1 norm {l1} in the DCT graph");
            Lin(c)
        }
    }

    impl Add for Lin {
        type Output = Lin;
        fn add(self, o: Lin) -> Lin {
            Lin::new(from_fn(|k| self.0[k] + o.0[k]))
        }
    }

    impl Sub for Lin {
        type Output = Lin;
        fn sub(self, o: Lin) -> Lin {
            Lin::new(from_fn(|k| self.0[k] - o.0[k]))
        }
    }

    impl Neg for Lin {
        type Output = Lin;
        fn neg(self) -> Lin {
            Lin::new(self.0.map(|v| -v))
        }
    }

    fn q31(c: i32) -> f64 {
        c as f64 / (1u64 << 31) as f64
    }

    impl Lane for Lin {
        fn rot(a: Lin, b: Lin, [c, s]: [i32; 2]) -> (Lin, Lin) {
            let (c, s) = (q31(c), q31(s));
            let re = Lin::new(from_fn(|k| a.0[k] * c + b.0[k] * s));
            (re, Lin::new(from_fn(|k| b.0[k] * c - a.0[k] * s)))
        }
        fn mul_sqrt1_2(self) -> Lin {
            Lin::new(self.0.map(|v| v * q31(SQRT1_2)))
        }
    }

    /// The DCT graph, run on linear forms, computes X_n = sum_k x_k cos(n (2k + 1) pi/64) with
    /// its Q31 constants, and no value in it has an L1 norm above 32. So with DCT inputs
    /// |x| <= 2^25 (below 2.0 in Q24, after the block shift) every i32 the graph makes stays
    /// below 2^30 plus its rounding, and none can overflow.
    #[test]
    fn dct_graph_is_dct2_within_headroom() {
        let x: [Lin; 32] = from_fn(|k| Lin(from_fn(|i| (i == k) as u8 as f64)));
        for (n, y) in dct2_32(&x).iter().enumerate() {
            for (k, &c) in y.0.iter().enumerate() {
                let want = (n as f64 * (2 * k + 1) as f64 * PI / 64.0).cos();
                assert!(
                    (c - want).abs() < 1e-8,
                    "X_{n}, input {k}: {c}, want {want}"
                );
            }
        }
    }
}
