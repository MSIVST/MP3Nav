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
//! The factors are Q31 constants; each product is 64-bit, rounded to nearest (halves up) and
//! clamped to i32, so nothing wraps.
use crate::header::{Header, Mode};
use crate::l3::scalefactors::Scalefactors;
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::sfb;

/// 2^(-r/4) in Q31 for r = 0..3, rounded to nearest; r = 2 is 1/√2 (PROVENANCE.md).
const POW2_NEG_QUARTER: [u32; 4] = [2_147_483_648, 1_805_811_301, 1_518_500_250, 1_276_901_417];

/// MPEG-1 intensity kL = t/(1 + t), t = tan(p π/12), in Q31 for p = 0..6, rounded to nearest
/// (PROVENANCE.md); kR(p) = kL(6 - p).
const IS_RATIO: [u32; 7] =
    [0, 453_816_693, 786_033_569, 1_073_741_824, 1_361_450_079, 1_693_666_955, 2_147_483_648];

/// A factor: Q31 mantissa and extra right shift.
type Factor = (u32, u32);
const ONE: Factor = (1 << 31, 0);

/// round(x m 2^-(31 + sh)), halves up, clamped to i32. |x m| stays below 2^63 - 2^61:
/// |x| <= 2^32 with m = 1/√2 (MS), or |x| <= 2^31 with m <= 2^31 (intensity); sh <= 31.
fn mul(x: i64, (m, sh): Factor) -> i32 {
    let s = 31 + sh;
    ((x * m as i64 + (1 << (s - 1))) >> s).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Intensity factors (kL, kR) of a legal position `p` (MPEG-1: p <= 6).
fn factors(lsf: bool, intensity_scale: u32, p: u8) -> (Factor, Factor) {
    if !lsf {
        let p = p as usize;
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
        match self {
            Layout::Long(t) => Band { lo: t[i] as usize, hi: t[i + 1] as usize, sfb: i, win: None },
            Layout::Short(t) => {
                let (b, w) = (i / 3, i % 3);
                let width = (t[b + 1] - t[b]) as usize;
                let lo = 3 * t[b] as usize + w * width;
                Band { lo, hi: lo + width, sfb: b, win: Some(w) }
            }
            Layout::Mixed(t, n_long) => {
                let (lo, hi) = (t[i] as usize, t[i + 1] as usize);
                match i.checked_sub(n_long) {
                    None => Band { lo, hi, sfb: i, win: None },
                    Some(k) => Band { lo, hi, sfb: 3 + k / 3, win: Some(k % 3) },
                }
            }
        }
    }
}

/// Stereo processing of one granule in place: `xr` = [left, right] in Q26, `end` = each
/// channel's Huffman end (lines from it on are 0). Acts only in joint stereo:
/// `mode_extension` bit 1 = MS, bit 0 = intensity. The band layout, intensity positions
/// (scalefactors), illegal values and intensity_scale (LSF: `scalefac_compress` & 1) are the
/// right channel's.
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
    let [left, right] = xr;
    // Lines from here on are 0 in both channels and stay 0 under every coding.
    let limit = end[0].max(end[1]).min(576);
    if h.mode_extension & 1 == 0 {
        if ms {
            mid_side(&mut left[..limit], &mut right[..limit]);
        }
        return;
    }

    // bound[w]: index of the first band above window w's last non-zero right line.
    let layout = Layout::new(h, gc_right);
    let rend = end[1].min(576);
    let mut bound = [0; 3];
    for i in 0..layout.len() {
        let b = layout.band(i);
        if right.get(b.lo..b.hi.min(rend)).is_some_and(|s| s.iter().any(|&v| v != 0)) {
            match b.win {
                Some(w) => bound[w] = i + 1,
                None => bound = [i + 1; 3],
            }
        }
    }
    let long_bound = bound[0].max(bound[1]).max(bound[2]);

    let lsf = h.is_lsf();
    let intensity_scale = (gc_right.scalefac_compress & 1) as u32;
    // The intensity position of the band below, per window (None: not intensity-coded).
    let mut below = [None; 3];
    for i in 0..layout.len() {
        let b = layout.band(i);
        let pos = if b.top() {
            below[b.win.unwrap_or(0)]
        } else {
            let (p, illegal) = match b.win {
                None => (sf_right.l[b.sfb], sf_right.illegal_l[b.sfb]),
                Some(w) => (sf_right.s[b.sfb][w], sf_right.illegal_s[b.sfb][w]),
            };
            let legal = if lsf { p < illegal } else { p < 7 };
            let above = i >= b.win.map_or(long_bound, |w| bound[w]);
            (above && legal).then_some(p)
        };
        match b.win {
            Some(w) => below[w] = pos,
            None => below = [pos; 3],
        }
        let lines = b.lo..b.hi.min(limit).max(b.lo);
        let (l, r) = (&mut left[lines.clone()], &mut right[lines]);
        match pos {
            Some(p) => {
                let (kl, kr) = factors(lsf, intensity_scale, p);
                for (l, r) in l.iter_mut().zip(r) {
                    let x = *l as i64;
                    *l = mul(x, kl);
                    *r = mul(x, kr);
                }
            }
            None if ms => mid_side(l, r),
            None => {}
        }
    }
}

/// L = (M + S)/√2, R = (M - S)/√2 on the paired lines.
fn mid_side(left: &mut [i32], right: &mut [i32]) {
    for (l, r) in left.iter_mut().zip(right) {
        let (m, s) = (*l as i64, *r as i64);
        *l = mul(m + s, (POW2_NEG_QUARTER[2], 0));
        *r = mul(m - s, (POW2_NEG_QUARTER[2], 0));
    }
}
