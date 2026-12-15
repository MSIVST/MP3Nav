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
//! Number formats: S (Q26) is rounded to Q24 for the DCT; X is kept in Q24 (i32); D is Q16 and
//! exact; each output sums its 16 X D products in i64 (Q40: 2^25 per PCM LSB) and is rounded
//! once to PCM (halves up) and saturated. Every value in the DCT graph is a linear form of its
//! inputs with an L1 norm of at most 32 (test `dct_graph_is_dct2_within_headroom`), so DCT
//! inputs of at most 2^25 (2.0) keep every i32 below 2^30 plus rounding. A slot with some
//! |S| >= 2.0 is shifted right by the extra bits before the DCT and its X shifted back,
//! saturating at i32; |X| reaches 128 (the Q24 limit) only when the slot's |S| sum to 128.
use core::ops::{Add, Neg, Sub};

use crate::fixed::mulh;
use crate::tables::window::{D, POST2, POST4, POST8, POST16, PRE4, PRE8, PRE16, SQRT1_2};

/// Synthesis state of one channel: X_0..X_31 (Q24) of the last 16 slots, each written to rows r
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
    pub const fn new() -> Self {
        Synth {
            x: [[0; 32]; 32],
            pos: 0,
        }
    }

    /// Clear the history: the next slots start from silence.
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
            _ => {
                let mut out = [0i16; 32];
                self.slot_into::<1>(s, &mut out);
                for (p, &v) in pcm.iter_mut().step_by(stride).zip(&out) {
                    *p = v;
                }
            }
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

    /// `slot` before rounding: `emit(j, acc)` once for each output j < 32, with acc in Q40
    /// (2^25 per PCM LSB), not clamped.
    pub(crate) fn slot_unrounded(&mut self, s: &[i32; 32], mut emit: impl FnMut(usize, i64)) {
        let pos = (self.pos.wrapping_sub(1) & 15) as usize;
        self.pos = pos as u32;
        let (new, copy) = self.x.split_at_mut(16);
        dct32(s, &mut new[pos]);
        copy_row(&mut copy[pos], &new[pos]);
        // Pairs of slots (2m old, 2m + 1 old), with the taps of pair m in W[j][_][m]. The sums
        // are exact (no overflow in i64), so the order of the products does not matter.
        let (ages, _) = self.x[pos..pos + 16].as_chunks::<2>();
        let mut out16 = 0i64;
        for ([_, o], w) in ages.iter().zip(&W[0][1]) {
            out16 += o[0] as i64 * w[1] as i64;
        }
        emit(0, window_sum(ages, 0, &W[0][0]));
        emit(16, out16);
        // Iterating over `W` instead costs 8% more instructions in `slot` on ARM1176.
        #[allow(clippy::needless_range_loop)]
        for j in 1..16 {
            emit(j, window_sum(ages, j, &W[j][0]));
            emit(32 - j, window_sum(ages, j, &W[j][1]));
        }
    }
}

impl Default for Synth {
    fn default() -> Self {
        Self::new()
    }
}

/// sum_m a_m w[m][0] + b_m w[m][1] (module docs). One sum at a time: with both of a pair's sums
/// in one loop, the compiler spilled the 16 history values they share. `ages` always holds 8
/// pairs; `take` tells the compiler so (both measured: 13% of `slot` on ARM1176).
#[inline(always)]
fn window_sum(ages: &[[[i32; 32]; 2]], j: usize, w: &[[i32; 2]; 8]) -> i64 {
    let j = j & 15; // j < 16 always: no bounds check, no panic path
    let mut sum = 0;
    for ([e, o], w) in ages.iter().take(8).zip(w) {
        sum += e[16 + j] as i64 * w[0] as i64 + o[16 - j] as i64 * w[1] as i64;
    }
    sum
}

/// The window taps of D in the order `slot_unrounded` reads them, signs folded in (module
/// docs): for pair m, W[j][0][m] = [D_(64m+j), -D_(64m+32+j)] for out_j, j < 16, and
/// W[j][1][m] = [-D_(64m+32-j), -D_(64m+64-j)] for out_(32-j), 0 < j < 16;
/// W[0][1][m] = [0, -D_(64m+48)] for out_16.
static W: [[[[i32; 2]; 8]; 2]; 16] = window_taps(&D);

const fn window_taps(d: &[i32; 512]) -> [[[[i32; 2]; 8]; 2]; 16] {
    let mut w = [[[[0; 2]; 8]; 2]; 16];
    let mut m = 0;
    while m < 8 {
        let r = 64 * m;
        w[0][0][m] = [d[r], -d[r + 32]];
        w[0][1][m] = [0, -d[r + 48]];
        let mut j = 1;
        while j < 16 {
            w[j][0][m] = [d[r + j], -d[r + 32 + j]];
            w[j][1][m] = [-d[r + 32 - j], -d[r + 64 - j]];
            j += 1;
        }
        m += 1;
    }
    w
}

/// Every |D| is below 2^20, so a window sum (16 products with an i32 X) stays below 2^55.
const _: () = {
    let mut i = 0;
    while i < D.len() {
        assert!(D[i] > -(1 << 20) && D[i] < 1 << 20);
        i += 1;
    }
};

/// Q40 (2^25 per LSB) to PCM: rounded to nearest, halves up, saturated, for |acc| < 2^56
/// (every window sum, see above).
fn to_pcm(acc: i64) -> i16 {
    // Below 2^56, (acc + 2^24) >> 25 fits an i32, so its low word is exact, and the clamp is an
    // i32 one (one `ssat` on ARMv6) instead of an i64 one.
    let v = ((acc + (1 << 24)) >> 25) as i32;
    v.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

/// X_n = sum_k S_k cos(n (2k + 1) pi/64), n < 32: S in Q26 to `x` in Q24, saturated.
fn dct32(s: &[i32; 32], x: &mut [i32; 32]) {
    // v ^ (v >> 31) is v, or -v - 1 for v < 0. The OR has the top bit of the largest: it is below
    // 2^n exactly when every v lies in -2^n..2^n.
    let m = s.iter().fold(0, |m, &v| m | (v ^ (v >> 31)) as u32);
    if m == 0 {
        // Every v is 0 or -1, which rounds to 0 in Q24. An all-zero slot's DCT is zero (plan 5):
        // skip the graph; the window sums over the older history in `slot_unrounded` are
        // unaffected.
        *x = [0; 32];
        return;
    }
    let bits = 32 - m.leading_zeros();
    let shift = bits.saturating_sub(DCT_INPUT_BITS);
    // Q26 to Q24 >> shift, rounded (halves up): floor((floor(v / 2^(shift + 1)) + 1) / 2).
    *x = dct2_32(&s.map(|v| ((v >> (shift + 1)) + 1) >> 1));
    if shift != 0 {
        for x in x.iter_mut() {
            *x = ((*x as i64) << shift).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        }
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
    const ZERO: Self;
    /// (a + ib) e^(-it) for r = [cos t, sin t] in Q31.
    fn rot(a: Self, b: Self, r: [i32; 2]) -> (Self, Self);
    /// self / sqrt(2).
    fn mul_sqrt1_2(self) -> Self;
}

impl Lane for i32 {
    const ZERO: i32 = 0;
    fn rot(a: i32, b: i32, [c, s]: [i32; 2]) -> (i32, i32) {
        (2 * (mulh(a, c) + mulh(b, s)), 2 * (mulh(b, c) - mulh(a, s)))
    }
    fn mul_sqrt1_2(self) -> i32 {
        2 * mulh(self, SQRT1_2)
    }
}

/// A complex value (re, im).
type Cx<L> = (L, L);

/// (x_k + x_(N-1-k), x_k - x_(N-1-k)) for k < H = N/2.
fn split<L: Lane, const N: usize, const H: usize>(x: &[L; N]) -> ([L; H], [L; H]) {
    const { assert!(N == 2 * H) };
    let (mut g, mut h) = ([L::ZERO; H], [L::ZERO; H]);
    for k in 0..H {
        g[k] = x[k] + x[N - 1 - k];
        h[k] = x[k] - x[N - 1 - k];
    }
    (g, h)
}

/// [e_0, o_0, e_1, o_1, ...].
fn interleave<L: Lane, const N: usize, const H: usize>(e: [L; H], o: [L; H]) -> [L; N] {
    const { assert!(N == 2 * H) };
    let mut x = [L::ZERO; N];
    for p in 0..H {
        x[2 * p] = e[p];
        x[2 * p + 1] = o[p];
    }
    x
}

/// DCT-II X_n = sum_k x_k cos(pi n (2k + 1)/(2N)) of N = 32, 16, 8, 4, 2 points (module docs).
fn dct2_32<L: Lane>(x: &[L; 32]) -> [L; 32] {
    let (g, h) = split(x);
    interleave(dct2_16(&g), dct4(&h, &PRE16, &POST16, dft8))
}

fn dct2_16<L: Lane>(x: &[L; 16]) -> [L; 16] {
    let (g, h) = split(x);
    interleave(dct2_8(&g), dct4(&h, &PRE8, &POST8, dft4))
}

fn dct2_8<L: Lane>(x: &[L; 8]) -> [L; 8] {
    let (g, h) = split(x);
    interleave(dct2_4(&g), dct4(&h, &PRE4, &POST4, dft2))
}

fn dct2_4<L: Lane>(x: &[L; 4]) -> [L; 4] {
    let (g, h) = split(x);
    interleave(dct2_2(&g), dct4(&h, &[], &POST2, |_: &mut [Cx<L>; 1]| {}))
}

fn dct2_2<L: Lane>(x: &[L; 2]) -> [L; 2] {
    [x[0] + x[1], (x[0] - x[1]).mul_sqrt1_2()]
}

/// DCT-IV y_j = sum_k u_k cos(pi (2j + 1)(2k + 1)/(4N)) of N points through the complex
/// H = N/2-point `dft`, with the pre-twiddles e^(-i pi n/N) of n = 1..H-1 in `pre` and the
/// post-twiddles e^(-i pi (4m + 1)/(4N)) in `post` (module docs).
fn dct4<L: Lane, const N: usize, const H: usize>(
    u: &[L; N],
    pre: &[[i32; 2]],
    post: &[[i32; 2]; H],
    dft: impl Fn(&mut [Cx<L>; H]),
) -> [L; N] {
    const { assert!(N == 2 * H) };
    let mut z = [(L::ZERO, L::ZERO); H];
    for (n, z) in z.iter_mut().enumerate() {
        *z = (u[2 * n], u[N - 1 - 2 * n]);
    }
    for (z, &r) in z[1..].iter_mut().zip(pre) {
        *z = L::rot(z.0, z.1, r);
    }
    dft(&mut z);
    let mut y = [L::ZERO; N];
    for (m, (&(re, im), &r)) in z.iter().zip(post).enumerate() {
        let (yr, yi) = L::rot(re, im, r);
        y[2 * m] = yr;
        y[N - 1 - 2 * m] = -yi;
    }
    y
}

/// 2-point DFT.
fn dft2<L: Lane>(z: &mut [Cx<L>; 2]) {
    let [a, b] = *z;
    *z = [(a.0 + b.0, a.1 + b.1), (a.0 - b.0, a.1 - b.1)];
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
    for m in 0..4 {
        z[m] = (e[m].0 + o[m].0, e[m].1 + o[m].1);
        z[m + 4] = (e[m].0 - o[m].0, e[m].1 - o[m].1);
    }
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
                let d = acc as f64 / (1u64 << 25) as f64 - exact[j];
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

    /// SPEC 4.4: halves round up, and PCM saturates.
    #[test]
    fn to_pcm_rounds_halves_up_and_saturates() {
        let lsb = 1i64 << 25;
        for (acc, want) in [
            (lsb / 2, 1),
            (lsb / 2 - 1, 0),
            (-lsb / 2, 0),
            (-lsb / 2 - 1, -1),
            (3 * lsb / 2, 2),
            (-3 * lsb / 2, -1),
            (32767 * lsb + lsb / 2, 32767),
            (-32768 * lsb - lsb / 2, -32768),
            (i64::MAX >> 15, 32767),
            (i64::MIN >> 15, -32768),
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
        const ZERO: Lin = Lin([0.0; 32]);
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
