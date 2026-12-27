//! Layer III stereo processing (ISO/IEC 11172-3 2.4.3.4.9; 13818-3 LSF intensity; SPEC 4.2):
//! MS and intensity stereo on both channels' requantised Q26 lines, before reordering.
//!
//! - MS: L = (M + S)/√2, R = (M - S)/√2.
//! - MPEG-1 intensity, is_pos 0-6: L = x kL, R = x kR, kL = t/(1 + t), kR = 1/(1 + t),
//!   t = tan(is_pos π/12), so kR(p) = kL(6 - p). Positions 7 and up are not intensity-coded.
//! - LSF intensity: io = 2^(-1/4) (intensity_scale 0) or 2^(-1/2), k = (is_pos + 1) >> 1;
//!   io^k is kL for odd is_pos and kR for even is_pos, the other factor is 1. A position equal
//!   to the band's illegal value (2^slen - 1, so 0 when slen = 0) is not intensity-coded.
//!
//! Intensity covers the bands above the last non-zero right line below end[1], per window for
//! short bands. The long part of a mixed block lies below every window, so its bands are above
//! the bound only when no window has a non-zero short line. The top band (long sfb 21, short
//! sfb 12), which has no scalefactor, takes the coding of the band below in the same window
//! (R10, R10a). Bands that are not intensity-coded get MS when it is on, else stay as they are.
//!
//! The factors are Q31 constants. Intensity products are 64-bit, rounded to nearest (halves up)
//! and clamped to i32; MS products are `mulh`'s, at most 4 Q26 units low, and the doubling of
//! their sum saturates. Nothing wraps.
use crate::fixed::mulh;
use crate::header::{Header, Mode};
use crate::l3::scalefactors::Scalefactors;
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::sfb;

/// 2^(-r/4) in Q31 for r = 0..3, rounded to nearest; r = 2 is 1/√2 (PROVENANCE.md).
const POW2_NEG_QUARTER: [u32; 4] = [2_147_483_648, 1_805_811_301, 1_518_500_250, 1_276_901_417];

/// MPEG-1 intensity kL = t/(1 + t), t = tan(p π/12), in Q31 for p = 0..6, rounded to nearest
/// (PROVENANCE.md); kR(p) = kL(6 - p).
const IS_RATIO: [u32; 7] = [
    0,
    453_816_693,
    786_033_569,
    1_073_741_824,
    1_361_450_079,
    1_693_666_955,
    2_147_483_648,
];

/// A factor: Q31 mantissa and extra right shift.
type Factor = (u32, u32);
const ONE: Factor = (1 << 31, 0);

/// round(x m 2^-(31 + sh)), halves up, clamped to i32. |x m| stays below 2^63 - 2^61:
/// |x| <= 2^31 with m <= 2^31; sh <= 31.
fn mul(x: i64, (m, sh): Factor) -> i32 {
    let s = 31 + sh;
    ((x * m as i64 + (1 << (s - 1))) >> s).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Intensity factors (kL, kR) of a legal position `p` (MPEG-1: p <= 6).
fn factors(lsf: bool, intensity_scale: u32, p: u8) -> (Factor, Factor) {
    if !lsf {
        // `process` passes only legal MPEG-1 positions (0-6): the clamp changes nothing, but lets
        // the compiler prove the indexing in range (no panic path, SPEC 3).
        let p = (p as usize).min(6);
        return ((IS_RATIO[p], 0), (IS_RATIO[6 - p], 0));
    }
    // io^k = 2^(-j/4). slen <= 5 gives p <= 30, so j <= 30; the shift limit only keeps
    // positions that no slen produces within `mul`'s range.
    let j = ((p as u32 + 1) >> 1) << intensity_scale;
    let k = (POW2_NEG_QUARTER[(j & 3) as usize], (j >> 2).min(31));
    if p & 1 == 1 { (k, ONE) } else { (ONE, k) }
}

/// One band: lines lo..hi, scalefactor band, window (None: long band).
#[derive(Clone, Copy)]
struct Band {
    lo: usize,
    hi: usize,
    sfb: usize,
    win: Option<usize>,
}

impl Band {
    /// Long sfb 21 or short sfb 12: no transmitted scalefactor.
    fn top(&self) -> bool {
        self.sfb == if self.win.is_some() { 12 } else { 21 }
    }
}

/// The right channel's band layout, in line order (the one requantisation walks).
#[derive(Clone, Copy)]
enum Layout {
    /// Long sfb 0-21.
    Long(&'static [u16; 23]),
    /// Short sfb 0-12, each as windows 0, 1, 2.
    Short(&'static [u16; 14]),
    /// `sfb::mixed` (R12b) and its number of long bands, then short sfb 3-12 by window; the
    /// padding after sfb 12 is not a band.
    Mixed(&'static [u16; 39], usize),
}

impl Layout {
    fn new(h: &Header, gc: &GranuleChannel) -> Layout {
        if !(gc.window_switching && gc.block_type == 2) {
            Layout::Long(sfb::long(h))
        } else if !gc.mixed_block {
            Layout::Short(sfb::short(h))
        } else {
            Layout::Mixed(sfb::mixed(h), sfb::mixed_long_bands(h))
        }
    }

    fn len(self) -> usize {
        match self {
            Layout::Long(_) => 22,
            Layout::Short(_) => 39,
            Layout::Mixed(_, n_long) => n_long + 30,
        }
    }

    fn band(self, i: usize) -> Band {
        // Edges k and k + 1 of a table. Every band below `len()` lies inside the tables; `get`
        // keeps this free of panic paths (SPEC 3), and past the tables gives an empty band at 576.
        let edges = |t: &[u16], k: usize| match t.get(k..k + 2) {
            Some(&[lo, hi]) => (lo as usize, hi as usize),
            _ => (576, 576),
        };
        match self {
            Layout::Long(t) => {
                let (lo, hi) = edges(t, i);
                Band {
                    lo,
                    hi,
                    sfb: i,
                    win: None,
                }
            }
            Layout::Short(t) => {
                let (b, w) = (i / 3, i % 3);
                let (start, next) = edges(t, b);
                let width = next - start;
                let lo = 3 * start + w * width;
                Band {
                    lo,
                    hi: lo + width,
                    sfb: b,
                    win: Some(w),
                }
            }
            Layout::Mixed(t, n_long) => {
                let (lo, hi) = edges(t, i);
                match i.checked_sub(n_long) {
                    None => Band {
                        lo,
                        hi,
                        sfb: i,
                        win: None,
                    },
                    Some(k) => Band {
                        lo,
                        hi,
                        sfb: 3 + k / 3,
                        win: Some(k % 3),
                    },
                }
            }
        }
    }
}

/// Sets window `win`'s entry of `a`, or every window's for a long band (`None`).
fn set<T: Copy>(a: &mut [T; 3], win: Option<usize>, v: T) {
    match win {
        Some(w) => {
            if let Some(x) = a.get_mut(w) {
                *x = v;
            }
        }
        None => *a = [v; 3],
    }
}

/// Band `b`'s intensity position and that band's illegal value; `None` only for a band outside
/// the scalefactor tables.
fn position(sf: &Scalefactors, b: &Band) -> Option<(u8, u8)> {
    Some(match b.win {
        None => (*sf.l.get(b.sfb)?, *sf.illegal_l.get(b.sfb)?),
        Some(w) => (*sf.s.get(b.sfb)?.get(w)?, *sf.illegal_s.get(b.sfb)?.get(w)?),
    })
}

/// Stereo processing of one granule in place: `xr` = [left, right] in Q26, `end` = each
/// channel's Huffman end (lines from it on are 0). Acts only in joint stereo:
/// `mode_extension` bit 1 = MS, bit 0 = intensity. The band layout, intensity positions
/// (scalefactors), illegal values and intensity_scale (LSF: `scalefac_compress` & 1) are the
/// right channel's.
///
/// Not inlined (plan 5): inlined, its band-array locals inflate `frame_l3`'s frame, which is
/// the base of every call chain in the decoder (T7 stack). Out of line it costs one call per
/// granule.
#[inline(never)]
pub fn process(
    h: &Header,
    gc_right: &GranuleChannel,
    sf_right: &Scalefactors,
    xr: &mut [[i32; 576]; 2],
    end: [usize; 2],
) {
    if h.mode != Mode::JointStereo {
        return;
    }
    let ms = h.mode_extension & 2 != 0;
    // Lines from here on are 0 in both channels and stay 0 under every coding.
    let limit = end[0].max(end[1]).min(576);
    if h.mode_extension & 1 == 0 {
        let scale = if ms { SQRT1_2 } else { -2 };
        mid_side(xr, 0, limit, scale);
        return;
    }
    process_intensity(h, gc_right, sf_right, xr, end, limit, ms);
}

#[inline(never)]
#[optimize(size)]
#[allow(clippy::too_many_arguments)]
fn process_intensity(
    h: &Header,
    gc_right: &GranuleChannel,
    sf_right: &Scalefactors,
    xr: &mut [[i32; 576]; 2],
    end: [usize; 2],
    limit: usize,
    ms: bool,
) {
    // bound[w]: index of the first band above window w's last non-zero right line.
    let layout = Layout::new(h, gc_right);
    let rend = end[1].min(576);
    let mut bound = [0; 3];
    for i in 0..layout.len() {
        let b = layout.band(i);
        if xr[1]
            .get(b.lo..b.hi.min(rend))
            .is_some_and(|s| s.iter().any(|&v| v != 0))
        {
            set(&mut bound, b.win, i + 1);
        }
    }
    let long_bound = bound[0].max(bound[1]).max(bound[2]);

    let lsf = h.is_lsf();
    let intensity_scale = (gc_right.scalefac_compress & 1) as u32;
    // The intensity position of the band below, per window (None: not intensity-coded).
    let mut below = [None; 3];
    for i in 0..layout.len() {
        let b = layout.band(i);
        // Lookups use `get` (no panic path, SPEC 3); a band outside the tables, which `Layout`
        // never gives, would be not intensity-coded and change no line.
        let pos = if b.top() {
            below.get(b.win.unwrap_or(0)).copied().flatten()
        } else {
            let first = b.win.map_or(Some(long_bound), |w| bound.get(w).copied());
            let above = first.is_some_and(|first| i >= first);
            let legal = |(p, illegal): (u8, u8)| if lsf { p < illegal } else { p < 7 };
            position(sf_right, &b)
                .filter(|&pi| above && legal(pi))
                .map(|(p, _)| p)
        };
        set(&mut below, b.win, pos);
        let hi = b.hi.min(limit).max(b.lo);
        match pos {
            Some(p) => {
                let [left, right] = xr;
                let (Some(l), Some(r)) = (left.get_mut(b.lo..hi), right.get_mut(b.lo..hi)) else {
                    continue;
                };
                let (kl, kr) = factors(lsf, intensity_scale, p);
                for (l, r) in l.iter_mut().zip(r) {
                    let x = *l as i64;
                    *l = mul(x, kl);
                    *r = mul(x, kr);
                }
            }
            None if ms => mid_side(xr, b.lo, hi, SQRT1_2),
            None => {}
        }
    }
}

/// 1/√2 in Q31.
const SQRT1_2: i32 = POW2_NEG_QUARTER[2] as i32;

/// L = (M + S)/√2, R = (M - S)/√2 on `lo..hi` of `xr = [left, right]`. Each product is at most
/// 2^31/(2√2) in magnitude, so the sums fit an i32 before they are doubled.
/// Passing `scale` as a signed non-constant (`SQRT1_2` or `-2`) keeps LLVM's range analysis from
/// proving `scale >= 0` after `scale == -2` (since `[-2, SQRT1_2] \ {-2}` still includes `-1`),
/// so `mulh` lowers to 1-instruction ARMv6 `smmul` instead of `umull + asr #31 + mla`.
#[inline(never)]
fn mid_side(xr: &mut [[i32; 576]; 2], lo: usize, hi: usize, scale: i32) {
    if scale == -2 {
        return;
    }
    let [left, right] = xr;
    let (Some(left), Some(right)) = (left.get_mut(lo..hi), right.get_mut(lo..hi)) else {
        return;
    };
    let (l4, lr) = left.as_chunks_mut::<4>();
    let (r4, rr) = right.as_chunks_mut::<4>();
    for (ls, rs) in l4.iter_mut().zip(r4) {
        macro_rules! pair {
            ($i:expr) => {{
                let (m, s) = (mulh(ls[$i], scale), mulh(rs[$i], scale));
                ls[$i] = (m + s).saturating_add(m + s);
                rs[$i] = (m - s).saturating_add(m - s);
            }};
        }
        pair!(0);
        pair!(1);
        pair!(2);
        pair!(3);
    }
    for (l, r) in lr.iter_mut().zip(rr) {
        let (m, s) = (mulh(*l, scale), mulh(*r, scale));
        *l = (m + s).saturating_add(m + s);
        *r = (m - s).saturating_add(m - s);
    }
}
