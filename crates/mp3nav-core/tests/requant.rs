//! Layer III requantisation (ISO/IEC 11172-3 2.4.3.4.7; SPEC 4.2, 5) and the mixed-block band
//! layout it walks (ruling R12b).
use mp3nav_core::header::*;
use mp3nav_core::l3::requant::requantize;
use mp3nav_core::l3::scalefactors::Scalefactors;
use mp3nav_core::l3::sideinfo::GranuleChannel;
use mp3nav_core::tables::sfb;

/// (version bits, sample-rate index, rate): all nine Layer III sample rates.
const RATES: [(u8, u8, u32); 9] = [
    (3, 0, 44_100),
    (3, 1, 48_000),
    (3, 2, 32_000),
    (2, 0, 22_050),
    (2, 1, 24_000),
    (2, 2, 16_000),
    (0, 0, 11_025),
    (0, 1, 12_000),
    (0, 2, 8_000),
];

/// A parsed Layer III stereo header for version bits `ver` (3 MPEG-1, 2 MPEG-2, 0 MPEG-2.5).
fn hdr(ver: u8, sr: u8) -> Header {
    parse_header([0xFF, 0xE3 | ver << 3, 0x10 | sr << 2, 0x00]).unwrap()
}

fn headers() -> impl Iterator<Item = Header> {
    RATES.iter().map(|&(v, s, _)| hdr(v, s))
}

/// Largest |is| the Huffman syntax can produce: 15 + 2^13 - 1 (SPEC 4.2).
const MAX_IS: i32 = 8206;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Block {
    /// block_type 0, or a window-switching start (1) or stop (3) block.
    Long,
    Short,
    Mixed,
}
const BLOCKS: [Block; 3] = [Block::Long, Block::Short, Block::Mixed];

fn gc_for(block: Block) -> GranuleChannel {
    let (window_switching, block_type, mixed_block) = match block {
        Block::Long => (false, 0, false),
        Block::Short => (true, 2, false),
        Block::Mixed => (true, 2, true),
    };
    GranuleChannel {
        window_switching,
        block_type,
        mixed_block,
        ..Default::default()
    }
}

/// Deterministic xorshift.
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.below((hi - lo + 1) as u32) as i32
    }
    fn bit(&mut self) -> bool {
        self.next() & 1 != 0
    }
}

/// `pretab` of long sfb 0-20 as SPEC 4.2 and ISO/IEC 11172-3 Annex B list it; band 21 has none.
/// The model uses this literal row, not the crate's table.
const SPEC_PRETAB: [u8; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// The f64 model of SPEC 4.2 without the |is|^(4/3) factor: the gain of every line, walking the
/// band layout of `block`. Long: 2^((global_gain - 210)/4) * 2^(-m (scalefac_l + preflag pretab));
/// short: 2^((global_gain - 210 - 8 subblock_gain[w])/4) * 2^(-m scalefac_s[w]); m = 0.5 or 1.
/// Mixed (R12b): the first `mixed_long_bands` bands of `sfb::mixed` are long sfb 0.., the rest
/// are short sfb 3.. by window (empty padding bands past sfb 12).
fn gains(h: &Header, gc: &GranuleChannel, sf: &Scalefactors, block: Block) -> Vec<f64> {
    let m = if gc.scalefac_scale { 1.0 } else { 0.5 };
    let g = gc.global_gain as f64 - 210.0;
    let long = |b: usize| {
        let pre = if sf.preflag {
            SPEC_PRETAB[b] as f64
        } else {
            0.0
        };
        (g / 4.0).exp2() * (-m * (sf.l[b] as f64 + pre)).exp2()
    };
    let short = |b: usize, w: usize| {
        let s = sf.s.get(b).map_or(0, |s| s[w]) as f64;
        ((g - 8.0 * gc.subblock_gain[w] as f64) / 4.0).exp2() * (-m * s).exp2()
    };
    let mut out = vec![f64::NAN; 576];
    match block {
        Block::Long => {
            let l = sfb::long(h);
            for b in 0..22 {
                out[l[b] as usize..l[b + 1] as usize].fill(long(b));
            }
        }
        Block::Short => {
            let s = sfb::short(h);
            for b in 0..13 {
                let (lo, width) = (3 * s[b] as usize, (s[b + 1] - s[b]) as usize);
                for w in 0..3 {
                    out[lo + w * width..lo + (w + 1) * width].fill(short(b, w));
                }
            }
        }
        Block::Mixed => {
            let st = sfb::mixed(h);
            let n_long = sfb::mixed_long_bands(h);
            for b in 0..st.len() - 1 {
                let v = match b.checked_sub(n_long) {
                    None => long(b),
                    Some(k) => short(3 + k / 3, k % 3),
                };
                out[st[b] as usize..st[b + 1] as usize].fill(v);
            }
        }
    }
    assert!(
        out.iter().all(|v| !v.is_nan()),
        "{block:?}: a line is in no band"
    );
    out
}

/// +mag(0), -mag(1), +mag(2), ... over the 576 lines.
fn alternating(mag: impl Fn(usize) -> i32) -> [i32; 576] {
    core::array::from_fn(|i| if i % 2 == 0 { mag(i) } else { -mag(i) })
}

fn exact(is: i32, gain: f64) -> f64 {
    (is.unsigned_abs() as f64).powf(4.0 / 3.0) * gain * is.signum() as f64
}

/// Checks one line against the exact value: SPEC 5's |got/2^26 - exact| <= 2^-22 max(1, |exact|)
/// for |exact| <= 8. Above 8 the reference is the exact value clamped to the Q26 range (it
/// saturates, never wraps), with the tolerance of |exact| = 32 at most.
fn check_line(got: i32, exact: f64, what: &dyn Fn() -> String) {
    let want = (exact * 67_108_864.0).clamp(i32::MIN as f64, i32::MAX as f64);
    let tol = 16.0 * exact.abs().clamp(1.0, 32.0);
    assert!(
        (got as f64 - want).abs() <= tol,
        "{}: got {got} ({}), exact {exact} -> {want}",
        what(),
        got as f64 / 67_108_864.0
    );
}

#[test]
fn matches_f64_model() {
    let mut rng = Rng(0x6D2B_79F5);
    let hs: Vec<Header> = headers().collect();
    // Lines with 2^-20 <= |exact| <= 8, by block kind; and those of them with |is| >= 1024.
    let mut significant = [0usize; 3];
    let mut significant_big = 0;
    let mut saturated = 0;
    for case in 0..20_000 {
        let block = BLOCKS[case % 3];
        let h = hs[rng.below(9) as usize];
        let mut gc = gc_for(block);
        if block == Block::Long && rng.bit() {
            // Start or stop block: still long bands, whatever mixed_block says.
            gc.window_switching = true;
            gc.block_type = if rng.bit() { 1 } else { 3 };
            gc.mixed_block = rng.bit();
        }
        gc.global_gain = rng.range(0, 255) as u8;
        gc.scalefac_scale = rng.bit();
        gc.subblock_gain = [0; 3].map(|_| rng.range(0, 7) as u8);
        let mut sf = Scalefactors::default();
        sf.l.iter_mut()
            .take(21)
            .for_each(|v| *v = rng.range(0, 15) as u8);
        sf.s.iter_mut()
            .take(12)
            .flatten()
            .for_each(|v| *v = rng.range(0, 15) as u8);
        sf.preflag = rng.bit();
        gc.preflag = sf.preflag && !h.is_lsf();

        let mut is = [0i32; 576];
        for _ in 0..48 {
            let n = match rng.below(4) {
                0 => rng.range(1, 15),
                1 => rng.range(16, 1023),
                2 => rng.range(1024, MAX_IS),
                _ => [1, 2, 15, 16, 1023, 1024, 8205, MAX_IS][rng.below(8) as usize],
            };
            is[rng.below(576) as usize] = if rng.bit() { -n } else { n };
        }
        let end = if rng.below(4) == 0 {
            rng.below(577) as usize
        } else {
            576
        };
        let mut xr = [0x5A5A_5A5A; 576];
        requantize(&is, end, &gc, &sf, &h, &mut xr);

        let g = gains(&h, &gc, &sf, block);
        for i in 0..576 {
            let what = || {
                format!(
                    "case {case} {block:?} {} Hz {gc:?} line {i} is {}",
                    h.sample_rate, is[i]
                )
            };
            if i >= end {
                assert_eq!(xr[i], 0, "{}: past end {end}", what());
                continue;
            }
            let x = exact(is[i], g[i]);
            check_line(xr[i], x, &what);
            if (2f64.powi(-20)..=8.0).contains(&x.abs()) {
                significant[case % 3] += 1;
                significant_big += (is[i].abs() >= 1024) as usize;
            }
            saturated += (x.abs() >= 32.0) as usize;
        }
    }
    // The random cases must reach the bounded range for every block kind, the computed
    // (non-table) |is| range, and saturation.
    assert!(significant.iter().all(|&n| n > 20_000), "{significant:?}");
    assert!(significant_big > 5_000, "{significant_big}");
    assert!(saturated > 5_000, "{saturated}");
}

#[test]
fn exact_small_values() {
    for h in headers() {
        for block in BLOCKS {
            // is = +-1, global_gain 210, no scalefactors: +-1.0.
            let mut gc = gc_for(block);
            gc.global_gain = 210;
            let sf = Scalefactors::default();
            let is = alternating(|_| 1);
            let mut xr = [0; 576];
            requantize(&is, 576, &gc, &sf, &h, &mut xr);
            for i in 0..576 {
                assert_eq!(
                    xr[i],
                    is[i] << 26,
                    "{block:?} {} Hz line {i}",
                    h.sample_rate
                );
            }
            // Perfect cubes are exact too, in the table range and above it:
            // n^(4/3) * 2^((global_gain - 210)/4) = 1 for (n, global_gain) below.
            for (n, gain) in [(8, 194), (64, 178), (512, 162), (4096, 146)] {
                gc.global_gain = gain;
                let is = alternating(|_| n);
                requantize(&is, 576, &gc, &sf, &h, &mut xr);
                for i in 0..576 {
                    let what = format!("{block:?} {} Hz is {} line {i}", h.sample_rate, is[i]);
                    assert_eq!(xr[i], is[i].signum() << 26, "{what}");
                }
            }
        }
    }
}

#[test]
fn requant_saturates() {
    for h in headers() {
        for block in BLOCKS {
            let mut gc = gc_for(block);
            let mut sf = Scalefactors::default();
            let mut xr = [0; 576];

            // Loudest input: +-8206 at global_gain 255 saturate with their sign.
            gc.global_gain = 255;
            let is = alternating(|_| MAX_IS);
            requantize(&is, 576, &gc, &sf, &h, &mut xr);
            for (i, &x) in xr.iter().enumerate() {
                let want = if i % 2 == 0 { i32::MAX } else { i32::MIN };
                assert_eq!(x, want, "{block:?} {} Hz line {i}", h.sample_rate);
            }

            // Quietest gain with the largest scalefactors and subblock gains: everything is 0.
            gc.global_gain = 0;
            gc.scalefac_scale = true;
            gc.subblock_gain = [7; 3];
            sf.l = [15; 22];
            sf.s = [[15; 3]; 13];
            sf.preflag = true;
            requantize(&is, 576, &gc, &sf, &h, &mut xr);
            assert!(
                xr.iter().all(|&x| x == 0),
                "{block:?} {} Hz: {xr:?}",
                h.sample_rate
            );
        }
    }

    // No wrap-around at any exponent: every global_gain, with and without the largest
    // scalefactor and subblock gain terms, against the clamped exact value.
    let h = hdr(3, 0);
    let mags = [1, 2, 3, 15, 16, 100, 1023, 1024, 4096, 8205, MAX_IS];
    let is = alternating(|i| mags[i % mags.len()]);
    for block in [Block::Long, Block::Short] {
        for global_gain in 0..=255 {
            for scalefac_scale in [false, true] {
                for (scf, sbg) in [(0, 0), (15, 7)] {
                    let mut gc = gc_for(block);
                    gc.global_gain = global_gain;
                    gc.scalefac_scale = scalefac_scale;
                    gc.subblock_gain = [sbg; 3];
                    let mut sf = Scalefactors::default();
                    sf.l.iter_mut().take(21).for_each(|v| *v = scf);
                    sf.s.iter_mut().take(12).flatten().for_each(|v| *v = scf);
                    sf.preflag = scf != 0;
                    let mut xr = [0; 576];
                    requantize(&is, 576, &gc, &sf, &h, &mut xr);
                    let g = gains(&h, &gc, &sf, block);
                    for i in 0..576 {
                        let what = || format!("{block:?} {gc:?} line {i} is {}", is[i]);
                        check_line(xr[i], exact(is[i], g[i]), &what);
                    }
                }
            }
        }
    }
}

#[test]
fn zero_beyond_end() {
    for h in headers() {
        for block in BLOCKS {
            let mut gc = gc_for(block);
            gc.global_gain = 210;
            let sf = Scalefactors::default();
            let is = [1; 576];
            for end in [0, 1, 35, 36, 37, 100, 575, 576, 577, 10_000] {
                let mut xr = [0x5A5A_5A5A; 576];
                requantize(&is, end, &gc, &sf, &h, &mut xr);
                for (i, &x) in xr.iter().enumerate() {
                    let want = if i < end { 1 << 26 } else { 0 };
                    assert_eq!(x, want, "{block:?} {} Hz end {end} line {i}", h.sample_rate);
                }
            }
        }
    }
}

#[test]
fn mixed_layout() {
    for h in headers() {
        let rate = h.sample_rate;
        let st = sfb::mixed(&h);
        let n_long = sfb::mixed_long_bands(&h);
        assert_eq!(n_long, if h.is_lsf() { 6 } else { 8 }, "{rate}");
        assert_eq!(st[0], 0, "{rate}");
        assert!(st.windows(2).all(|w| w[0] <= w[1]), "{rate}: {st:?}");
        assert_eq!(*st.last().unwrap(), 576, "{rate}");
        assert_eq!(
            sfb::mixed_long_subbands(&h),
            if rate == 8_000 { 4 } else { 2 },
            "{rate}"
        );
        // R12b at every rate: long bands 0..n_long, then short sfb 3..12 by window, as in the
        // pure short layout from short band 3 on; 576 after the last band.
        let (long, short) = (sfb::long(&h), sfb::short(&h));
        assert_eq!(st[..=n_long], long[..=n_long], "{rate}");
        let mut want = Vec::new();
        for b in 3..13 {
            let width = short[b + 1] - short[b];
            for w in 0..3 {
                want.push(3 * short[b] + w * width);
            }
        }
        want.push(576);
        want.resize(st.len() - n_long, 576);
        assert_eq!(st[n_long..], want[..], "{rate}");
    }
}

/// R12b by hand, by rate as in `RATES`: the long/short split of a mixed block (long band
/// n_long = 3 x short band 3 = 18 x long subbands) and Huffman region1 (the end of the first
/// 8 bands, R7a). MPEG-1: 8 long bands up to line 36, region1 36. 22.05-12 kHz: 6 long bands of
/// 6 lines, then short sfb 3 (6 lines) in windows 0 and 1: 36 + 12 = 48. 8 kHz: 6 long bands of
/// 12 lines, then short sfb 3 (12 lines) in windows 0 and 1: 72 + 24 = 96.
const MIXED_SPLIT: [usize; 9] = [36, 36, 36, 36, 36, 36, 36, 36, 72];
const MIXED_REGION1: [usize; 9] = [36, 36, 36, 48, 48, 48, 48, 48, 96];

#[test]
fn mixed_split_all_rates() {
    for (k, h) in headers().enumerate() {
        let (rate, n_long, split) = (h.sample_rate, sfb::mixed_long_bands(&h), MIXED_SPLIT[k]);
        assert_eq!(
            sfb::long(&h)[n_long] as usize,
            split,
            "{rate}: long band {n_long}"
        );
        assert_eq!(
            3 * sfb::short(&h)[3] as usize,
            split,
            "{rate}: 3 x short band 3"
        );
        assert_eq!(
            18 * sfb::mixed_long_subbands(&h),
            split,
            "{rate}: long subbands"
        );
        assert_eq!(
            sfb::mixed(&h)[n_long] as usize,
            split,
            "{rate}: mixed layout"
        );
        assert_eq!(
            sfb::mixed_region1(&h),
            MIXED_REGION1[k],
            "{rate}: Huffman region1"
        );
    }
}

/// A scalefactor of a mixed block: long band, or short band and window.
#[derive(Clone, Copy, Debug)]
enum Slot {
    L(usize),
    S(usize, usize),
}
use Slot::{L, S};

/// MPEG-2.5 8 kHz mixed block (R12b) by hand: the lines (before reordering) of each band. Long
/// sfb 0-5 are 12 lines each, so the long part is lines 0-71 (4 subbands). Then short sfb 3-12,
/// windows 0, 1, 2 in turn, 12, 16, 20, 24, 28, 36, 2, 2, 2 and 26 lines per window (the 8 kHz
/// short widths are 8, 8, 8, 12, 16, ...). Nothing after short sfb 12: there is no sfb 13.
#[rustfmt::skip]
const MIXED_8K: [(usize, usize, Slot); 36] = [
    (0, 12, L(0)), (12, 24, L(1)), (24, 36, L(2)), (36, 48, L(3)), (48, 60, L(4)), (60, 72, L(5)),
    (72, 84, S(3, 0)), (84, 96, S(3, 1)), (96, 108, S(3, 2)),
    (108, 124, S(4, 0)), (124, 140, S(4, 1)), (140, 156, S(4, 2)),
    (156, 176, S(5, 0)), (176, 196, S(5, 1)), (196, 216, S(5, 2)),
    (216, 240, S(6, 0)), (240, 264, S(6, 1)), (264, 288, S(6, 2)),
    (288, 316, S(7, 0)), (316, 344, S(7, 1)), (344, 372, S(7, 2)),
    (372, 408, S(8, 0)), (408, 444, S(8, 1)), (444, 480, S(8, 2)),
    (480, 482, S(9, 0)), (482, 484, S(9, 1)), (484, 486, S(9, 2)),
    (486, 488, S(10, 0)), (488, 490, S(10, 1)), (490, 492, S(10, 2)),
    (492, 494, S(11, 0)), (494, 496, S(11, 1)), (496, 498, S(11, 2)),
    (498, 524, S(12, 0)), (524, 550, S(12, 1)), (550, 576, S(12, 2)),
];

#[test]
fn mixed_8k_by_hand() {
    let h = hdr(0, 2);
    assert_eq!((h.sample_rate, sfb::mixed_long_bands(&h)), (8_000, 6));
    // The layout: these 36 bands, then only empty padding (no short sfb 13).
    let st = sfb::mixed(&h);
    for (b, &(lo, hi, slot)) in MIXED_8K.iter().enumerate() {
        assert_eq!(
            (st[b] as usize, st[b + 1] as usize),
            (lo, hi),
            "band {b} ({slot:?})"
        );
    }
    assert!(st[MIXED_8K.len()..].iter().all(|&s| s == 576), "{st:?}");

    // Requantisation of 1.0 on every line, with m = 1 so a scalefactor of 1 halves a line and a
    // subblock_gain of 1 quarters it. Each transmitted scalefactor (long sfb 0-5, short sfb 3-11)
    // reaches exactly its own lines; each subblock_gain exactly its window's short lines, short
    // sfb 12 included, and never the long part.
    let mut gc = gc_for(Block::Mixed);
    gc.global_gain = 210;
    gc.scalefac_scale = true;
    let is = [1; 576];
    let mut xr = [0; 576];
    for &(lo, hi, slot) in MIXED_8K.iter().filter(|e| !matches!(e.2, S(12, _))) {
        let mut sf = Scalefactors::default();
        match slot {
            L(b) => sf.l[b] = 1,
            S(b, w) => sf.s[b][w] = 1,
        }
        requantize(&is, 576, &gc, &sf, &h, &mut xr);
        for (i, &x) in xr.iter().enumerate() {
            let want = if (lo..hi).contains(&i) {
                1 << 25
            } else {
                1 << 26
            };
            assert_eq!(x, want, "{slot:?} (lines {lo}..{hi}): line {i}");
        }
    }
    for win in 0..3 {
        gc.subblock_gain = [0; 3];
        gc.subblock_gain[win] = 1;
        requantize(&is, 576, &gc, &Scalefactors::default(), &h, &mut xr);
        for &(lo, hi, slot) in &MIXED_8K {
            let want = if matches!(slot, S(_, w) if w == win) {
                1 << 24
            } else {
                1 << 26
            };
            for (i, &x) in xr.iter().enumerate().take(hi).skip(lo) {
                assert_eq!(x, want, "subblock_gain[{win}], {slot:?}: line {i}");
            }
        }
    }
}
