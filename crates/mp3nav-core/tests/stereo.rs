//! Layer III stereo processing (ISO/IEC 11172-3 2.4.3.4.9; 13818-3 LSF intensity; SPEC 4.2, 5):
//! MS and intensity stereo against an f64 model of SPEC 4.2, within 16 Q26 units per line.
use core::f64::consts::{PI, SQRT_2};
use core::ops::Range;
use mp3nav_core::header::*;
use mp3nav_core::l3::scalefactors::Scalefactors;
use mp3nav_core::l3::sideinfo::GranuleChannel;
use mp3nav_core::l3::stereo::process;
use mp3nav_core::tables::sfb;

/// mode_extension bits (only in joint stereo).
const MS: u8 = 2;
const IS: u8 = 1;

/// SPEC 5: stereo error bound in Q26 units.
const TOL: f64 = 16.0;

/// A parsed Layer III joint-stereo header: version bits `ver` (3 MPEG-1, 2 MPEG-2, 0 MPEG-2.5),
/// sample-rate index `sr`, mode_extension `ext`.
fn hdr(ver: u8, sr: u8, ext: u8) -> Header {
    parse_header([0xFF, 0xE3 | ver << 3, 0x10 | sr << 2, 0x40 | ext << 4]).unwrap()
}

/// All nine Layer III sample rates as (version bits, sample-rate index).
const RATES: [(u8, u8); 9] = [
    (3, 0),
    (3, 1),
    (3, 2),
    (2, 0),
    (2, 1),
    (2, 2),
    (0, 0),
    (0, 1),
    (0, 2),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Block {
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
    /// A non-zero value with magnitude in [lo, hi] and a random sign.
    fn nonzero(&mut self, lo: i32, hi: i32) -> i32 {
        let m = lo + self.below((hi - lo + 1) as u32) as i32;
        if self.next() & 1 != 0 { -m } else { m }
    }
}

/// Lines of long band `b`.
fn long_lines(h: &Header, b: usize) -> Range<usize> {
    let l = sfb::long(h);
    l[b] as usize..l[b + 1] as usize
}

/// Lines of short band `b`, window `w` (before reordering: band, then window, then frequency).
fn short_lines(h: &Header, b: usize, w: usize) -> Range<usize> {
    let s = sfb::short(h);
    let width = (s[b + 1] - s[b]) as usize;
    let lo = 3 * s[b] as usize + w * width;
    lo..lo + width
}

/// Where line `i` lies: (sfb, None) in a long band, (sfb, Some(window)) in a short band. Mixed
/// blocks (R12b): long bands below line long[mixed_long_bands], short bands above it at their
/// pure-short positions.
fn locate(h: &Header, block: Block, i: usize) -> (usize, Option<usize>) {
    let long = sfb::long(h);
    let short = sfb::short(h);
    let split = match block {
        Block::Long => 576,
        Block::Short => 0,
        Block::Mixed => long[sfb::mixed_long_bands(h)] as usize,
    };
    if i < split {
        ((0..22).find(|&b| i < long[b + 1] as usize).unwrap(), None)
    } else {
        let b = (0..13).find(|&b| i < 3 * short[b + 1] as usize).unwrap();
        let width = (short[b + 1] - short[b]) as usize;
        (b, Some((i - 3 * short[b] as usize) / width))
    }
}

/// How a band is coded.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Coding {
    Plain,
    Ms,
    Intensity(u8),
}

/// SPEC 4.2 for one line in f64 (Q26 units): (L, R) from the transmitted (l, r).
fn code_line(c: Coding, l: f64, r: f64, lsf: bool, intensity_scale: bool) -> (f64, f64) {
    match c {
        Coding::Plain => (l, r),
        Coding::Ms => ((l + r) / SQRT_2, (l - r) / SQRT_2),
        Coding::Intensity(p) if !lsf => {
            let t = (p as f64 * PI / 12.0).tan();
            (l * t / (1.0 + t), l / (1.0 + t))
        }
        Coding::Intensity(p) => {
            let io: f64 = if intensity_scale {
                0.5f64.sqrt()
            } else {
                2f64.powf(-0.25)
            };
            let p = p as i32;
            let (kl, kr) = if p == 0 {
                (1.0, 1.0)
            } else if p % 2 == 1 {
                (io.powi((p + 1) / 2), 1.0)
            } else {
                (1.0, io.powi(p / 2))
            };
            (l * kl, l * kr)
        }
    }
}

fn near(got: i32, want: f64, what: &dyn Fn() -> String) {
    let want = want.clamp(i32::MIN as f64, i32::MAX as f64);
    assert!(
        (got as f64 - want).abs() <= TOL,
        "{}: got {got}, want {want}",
        what()
    );
}

/// One granule's stereo input: right-channel side info and scalefactors (intensity positions),
/// both channels' Q26 lines and Huffman ends.
#[derive(Clone)]
struct Case {
    h: Header,
    block: Block,
    gc: GranuleChannel,
    sf: Scalefactors,
    xr: [[i32; 576]; 2],
    end: [usize; 2],
}

impl Case {
    /// Zero lines, ends at 576; illegal positions 7 (MPEG-1) or 15 (LSF, as for slen 4).
    fn new(h: Header, block: Block) -> Case {
        let ill = if h.is_lsf() { 15 } else { 7 };
        let sf = Scalefactors {
            illegal_l: [ill; 22],
            illegal_s: [[ill; 3]; 13],
            ..Default::default()
        };
        Case {
            h,
            block,
            gc: gc_for(block),
            sf,
            xr: [[0; 576]; 2],
            end: [576; 2],
        }
    }

    fn lsf(&self) -> bool {
        self.h.is_lsf()
    }

    fn intensity_scale(&self) -> bool {
        self.gc.scalefac_compress & 1 != 0
    }

    /// Random non-zero left lines below end[0], large enough that every coding is told apart.
    fn fill_left(&mut self, rng: &mut Rng) {
        for i in 0..self.end[0] {
            self.xr[0][i] = rng.nonzero(1 << 20, 1 << 28);
        }
    }

    /// Random non-zero right lines in `lines`.
    fn fill_right(&mut self, rng: &mut Rng, lines: Range<usize>) {
        for i in lines {
            self.xr[1][i] = rng.nonzero(1, 1 << 28);
        }
    }

    /// Sets the intensity position of each long band b in `bands` to f(b).
    fn set_long(&mut self, bands: Range<usize>, mut f: impl FnMut(usize) -> u8) {
        let l = self
            .sf
            .l
            .iter_mut()
            .enumerate()
            .take(bands.end)
            .skip(bands.start);
        l.for_each(|(b, v)| *v = f(b));
    }

    /// Sets the intensity position of each short band b in `bands`, window w, to f(b, w).
    fn set_short(&mut self, bands: Range<usize>, mut f: impl FnMut(usize, usize) -> u8) {
        for (b, row) in self
            .sf
            .s
            .iter_mut()
            .enumerate()
            .take(bands.end)
            .skip(bands.start)
        {
            row.iter_mut().enumerate().for_each(|(w, v)| *v = f(b, w));
        }
    }

    /// The f64 model of SPEC 4.2: the coding of every long band and of every short band and
    /// window. Intensity starts above the last non-zero right line below end[1], per window for
    /// short bands; a long band of a mixed block is above it only if no window has a non-zero
    /// short line (the long part lies below every window). Positions: MPEG-1 0-6 (7 illegal),
    /// LSF anything but the band's illegal value. Top band (long 21, short 12): the coding of
    /// the band below in the same window (R10, R10a).
    fn codings(&self) -> ([Coding; 22], [[Coding; 3]; 13]) {
        let joint = self.h.mode == Mode::JointStereo;
        let ms = joint && self.h.mode_extension & MS != 0;
        let is = joint && self.h.mode_extension & IS != 0;
        let other = if ms { Coding::Ms } else { Coding::Plain };
        let mut top_long: Option<usize> = None;
        let mut top_short: [Option<usize>; 3] = [None; 3];
        for i in (0..self.end[1].min(576)).filter(|&i| self.xr[1][i] != 0) {
            match locate(&self.h, self.block, i) {
                (b, None) => top_long = top_long.max(Some(b)),
                (b, Some(w)) => top_short[w] = top_short[w].max(Some(b)),
            }
        }
        let legal = |p: u8, ill: u8| if self.lsf() { p != ill } else { p <= 6 };
        let any_short = top_short.iter().any(Option::is_some);
        let mut long = [other; 22];
        for b in 0..22 {
            let above = !any_short && top_long.is_none_or(|t| b > t);
            long[b] = if b == 21 {
                long[20]
            } else if is && above && legal(self.sf.l[b], self.sf.illegal_l[b]) {
                Coding::Intensity(self.sf.l[b])
            } else {
                other
            };
        }
        let mut short = [[other; 3]; 13];
        for b in 0..13 {
            for w in 0..3 {
                let above = top_short[w].is_none_or(|t| b > t);
                short[b][w] = if b == 12 {
                    short[11][w]
                } else if is && above && legal(self.sf.s[b][w], self.sf.illegal_s[b][w]) {
                    Coding::Intensity(self.sf.s[b][w])
                } else {
                    other
                };
            }
        }
        (long, short)
    }

    /// Runs `process` on the case, checks every line of both channels against the f64 model
    /// and returns the output.
    fn run(&self, what: &str) -> [[i32; 576]; 2] {
        let mut out = self.xr;
        process(&self.h, &self.gc, &self.sf, &mut out, self.end);
        let (long, short) = self.codings();
        for i in 0..576 {
            let c = match locate(&self.h, self.block, i) {
                (b, None) => long[b],
                (b, Some(w)) => short[b][w],
            };
            let (l, r) = code_line(
                c,
                self.xr[0][i] as f64,
                self.xr[1][i] as f64,
                self.lsf(),
                self.intensity_scale(),
            );
            let id = |ch| move || format!("{what}: {:?} model {c:?} ch {ch} line {i}", self.block);
            near(out[0][i], l, &id(0));
            near(out[1][i], r, &id(1));
        }
        out
    }

    /// Asserts that `lines` of `out` are coded as `c` (SPEC 4.2 formulas on the input); the
    /// band must be non-empty and its left lines non-zero, so that the codings differ.
    fn expect(&self, out: &[[i32; 576]; 2], lines: Range<usize>, c: Coding, what: &str) {
        assert!(!lines.is_empty(), "{what}: empty band");
        for i in lines {
            assert!(self.xr[0][i] != 0, "{what}: line {i}: zero left input");
            let (l, r) = code_line(
                c,
                self.xr[0][i] as f64,
                self.xr[1][i] as f64,
                self.lsf(),
                self.intensity_scale(),
            );
            let id = |ch| move || format!("{what}: expected {c:?}: ch {ch} line {i}");
            near(out[0][i], l, &id(0));
            near(out[1][i], r, &id(1));
        }
    }
}

/// Not intensity-coded: MS when the MS bit is on, else left as it is.
fn fallback(ext: u8) -> Coding {
    if ext & MS != 0 {
        Coding::Ms
    } else {
        Coding::Plain
    }
}

#[test]
fn ms_only() {
    let mut rng = Rng(0x2545_F491);
    for &(v, s) in &RATES {
        for block in BLOCKS {
            for _ in 0..20 {
                let mut c = Case::new(hdr(v, s, MS), block);
                c.end = [rng.below(577) as usize, rng.below(577) as usize];
                for ch in 0..2 {
                    for i in 0..c.end[ch] {
                        c.xr[ch][i] = rng.nonzero(1, i32::MAX);
                    }
                }
                // Extremes: the sums and differences must saturate, never wrap.
                let ext = [
                    (i32::MIN, i32::MIN),
                    (i32::MAX, i32::MAX),
                    (i32::MIN, i32::MAX),
                ];
                let ext = ext
                    .iter()
                    .chain(&[(i32::MAX, i32::MIN), (i32::MIN, 0), (0, i32::MIN)]);
                for (i, &(l, r)) in ext.enumerate() {
                    c.xr[0][i] = l;
                    c.xr[1][i] = r;
                }
                c.end = [c.end[0].max(6), c.end[1].max(6)];
                let out = c.run("ms_only");
                assert_eq!(out[0][0], i32::MIN);
                assert_eq!(out[1][0], 0);
                assert_eq!(out[0][1], i32::MAX);
                assert_eq!(out[1][2], i32::MIN);
                assert_eq!(out[1][3], i32::MAX);

                // Joint stereo without the MS bit, and MS bits outside joint stereo: unchanged.
                for h in [
                    hdr(v, s, 0),
                    Header {
                        mode: Mode::Stereo,
                        mode_extension: 3,
                        ..c.h
                    },
                    Header {
                        mode: Mode::DualChannel,
                        mode_extension: 3,
                        ..c.h
                    },
                ] {
                    let mut out = c.xr;
                    process(&h, &c.gc, &c.sf, &mut out, c.end);
                    assert!(
                        out == c.xr,
                        "ms_only: {:?} ext {} changed",
                        h.mode,
                        h.mode_extension
                    );
                }
            }
        }
    }
}

#[test]
fn mpeg1_intensity_each_position() {
    let mut rng = Rng(0x1234_5678);
    for sr in 0..3 {
        for ext in [IS, MS | IS] {
            let mut c = Case::new(hdr(3, sr, ext), Block::Long);
            c.fill_left(&mut rng);
            // Right lines in bands 0-4 (the last one at the top of band 4): intensity from 5.
            let top = long_lines(&c.h, 4).end;
            c.fill_right(&mut rng, 0..top);
            c.end[1] = top;
            c.set_long(0..21, |b| (b % 7) as u8);
            let out = c.run("mpeg1_intensity_each_position");
            let what = format!("mpeg1_intensity_each_position sr {sr} ext {ext}");
            for b in 0..5 {
                c.expect(&out, long_lines(&c.h, b), fallback(ext), &what);
            }
            for b in 5..21 {
                c.expect(
                    &out,
                    long_lines(&c.h, b),
                    Coding::Intensity(c.sf.l[b]),
                    &what,
                );
            }
            // Bands 5-20 carry every position 0-6.
            let mut seen = [false; 7];
            (5..21).for_each(|b| seen[c.sf.l[b] as usize] = true);
            assert!(seen.iter().all(|&s| s), "{what}: not every position");
            // Position 6 gives the whole band to the left channel; position 0 to the right.
            let b6 = (5..21).find(|&b| c.sf.l[b] == 6).unwrap();
            assert!(long_lines(&c.h, b6).all(|i| out[0][i] == c.xr[0][i] && out[1][i] == 0));
            let b0 = (5..21).find(|&b| c.sf.l[b] == 0).unwrap();
            assert!(long_lines(&c.h, b0).all(|i| out[0][i] == 0 && out[1][i] == c.xr[0][i]));
        }
    }
}

#[test]
fn mpeg1_illegal_position_7_falls_back() {
    let mut rng = Rng(0x0BAD_F00D);
    for ext in [IS, MS | IS] {
        let what = format!("mpeg1_illegal_position_7_falls_back ext {ext}");
        // Long: right lines in bands 0-1 only; bands 2-20 alternate 7 and legal positions;
        // band 4 has 9 (slen1 = 4 allows it in bands 0-10), which is not a position 0-6 either.
        let mut c = Case::new(hdr(3, 0, ext), Block::Long);
        c.fill_left(&mut rng);
        let top = long_lines(&c.h, 1).end;
        c.fill_right(&mut rng, 0..top);
        c.set_long(2..21, |b| if b % 2 == 0 { 7 } else { (b % 7) as u8 });
        c.sf.l[4] = 9;
        let out = c.run(&what);
        for b in 2..21 {
            let want = if b % 2 == 0 {
                fallback(ext)
            } else {
                Coding::Intensity(c.sf.l[b])
            };
            c.expect(&out, long_lines(&c.h, b), want, &what);
        }
        // The left channel of an illegal band keeps its signal.
        assert!(long_lines(&c.h, 2).all(|i| out[0][i] != 0));

        // Short: position 7 in some windows of some bands.
        let mut c = Case::new(hdr(3, 1, ext), Block::Short);
        c.fill_left(&mut rng);
        c.set_short(0..12, |b, w| {
            if (b + w) % 3 == 0 {
                7
            } else {
                ((b + 2 * w) % 7) as u8
            }
        });
        let out = c.run(&what);
        for b in 0..12 {
            for w in 0..3 {
                let p = c.sf.s[b][w];
                let want = if p == 7 {
                    fallback(ext)
                } else {
                    Coding::Intensity(p)
                };
                c.expect(&out, short_lines(&c.h, b, w), want, &what);
            }
        }
    }
}

#[test]
fn lsf_intensity_both_scales() {
    let mut rng = Rng(0x5EED_0001);
    for &(v, s) in &RATES[3..] {
        for scale in [0, 1] {
            for ext in [IS, MS | IS] {
                let what = format!("lsf_intensity_both_scales {v}/{s} scale {scale} ext {ext}");
                // Long: right lines in bands 0-2; bands 3-20 cycle is_pos 0-14 (illegal 15).
                let mut c = Case::new(hdr(v, s, ext), Block::Long);
                c.gc.scalefac_compress = 2 * rng.below(256) as u16 + scale;
                c.fill_left(&mut rng);
                c.fill_right(&mut rng, 0..long_lines(&c.h, 2).end);
                c.set_long(3..21, |b| ((b - 3) % 15) as u8);
                let out = c.run(&what);
                for b in 3..21 {
                    c.expect(
                        &out,
                        long_lines(&c.h, b),
                        Coding::Intensity(c.sf.l[b]),
                        &what,
                    );
                }

                // Short: every window of bands 0-11 intensity-coded with is_pos 0-14.
                let mut c = Case::new(hdr(v, s, ext), Block::Short);
                c.gc.scalefac_compress = scale;
                c.fill_left(&mut rng);
                c.set_short(0..12, |b, w| ((3 * b + w) % 15) as u8);
                let out = c.run(&what);
                for b in 0..12 {
                    for w in 0..3 {
                        let want = Coding::Intensity(c.sf.s[b][w]);
                        c.expect(&out, short_lines(&c.h, b, w), want, &what);
                    }
                }
            }
        }
    }
}

#[test]
fn lsf_intensity_illegal_position() {
    let mut rng = Rng(0x0DDC_0FFE);
    // Illegal values 2^slen - 1 for slen 0-5, cycled over the bands; slen 0 has illegal 0, so
    // is_pos 0 there is not intensity-coded (R11).
    const ILLEGAL: [u8; 6] = [0, 1, 3, 7, 15, 31];
    for &(v, s) in &RATES[3..] {
        for ext in [IS, MS | IS] {
            for block in BLOCKS {
                let what = format!("lsf_intensity_illegal_position {v}/{s} {block:?} ext {ext}");
                let mut c = Case::new(hdr(v, s, ext), block);
                c.gc.scalefac_compress = rng.below(512) as u16;
                c.fill_left(&mut rng);
                let n_long = match block {
                    Block::Long => 21,
                    Block::Short => 0,
                    Block::Mixed => 6,
                };
                // Every other band takes the illegal value, the rest a legal one.
                let mut pos = |ill: u8, legal: bool| {
                    if legal && ill != 0 {
                        rng.below(ill as u32) as u8
                    } else {
                        ill
                    }
                };
                let long = c.sf.l.iter_mut().zip(&mut c.sf.illegal_l).take(n_long);
                for (b, (p, ill)) in long.enumerate() {
                    *ill = ILLEGAL[b % 6];
                    *p = pos(*ill, b % 2 == 1);
                }
                // LSF mixed blocks leave illegal_l from band 6 at 0: they must not be read.
                if block == Block::Mixed {
                    c.sf.illegal_l[6..].fill(0);
                    c.sf.l[6..].fill(9);
                }
                let first_short = if block == Block::Mixed { 3 } else { 0 };
                if block != Block::Long {
                    let short = c.sf.s.iter_mut().zip(&mut c.sf.illegal_s).enumerate();
                    for (b, (row, ill_row)) in short.take(12).skip(first_short) {
                        for (w, (p, ill)) in row.iter_mut().zip(ill_row).enumerate() {
                            *ill = ILLEGAL[(b + w) % 6];
                            *p = pos(*ill, (b + w) % 2 == 1);
                        }
                    }
                    c.sf.illegal_s[12] = c.sf.illegal_s[11];
                }
                let out = c.run(&what);
                let pick = |p: u8, ill: u8| {
                    if p == ill {
                        fallback(ext)
                    } else {
                        Coding::Intensity(p)
                    }
                };
                for b in 0..n_long {
                    let want = pick(c.sf.l[b], c.sf.illegal_l[b]);
                    c.expect(&out, long_lines(&c.h, b), want, &what);
                }
                if block != Block::Long {
                    for b in first_short..12 {
                        for w in 0..3 {
                            let want = pick(c.sf.s[b][w], c.sf.illegal_s[b][w]);
                            c.expect(&out, short_lines(&c.h, b, w), want, &what);
                        }
                    }
                }
                // The left channel is never zeroed (LSF factors lie in (0, 1]).
                assert!(
                    (0..576).all(|i| out[0][i] != 0),
                    "{what}: a zeroed left line"
                );
                // slen 0: is_pos 0 is the illegal value, so band 0 is not intensity-coded.
                if n_long > 0 {
                    assert_eq!((c.sf.l[0], c.sf.illegal_l[0]), (0, 0));
                    c.expect(&out, long_lines(&c.h, 0), fallback(ext), &what);
                }
            }
        }
    }
}

#[test]
fn intensity_starts_after_last_nonzero_right_line() {
    let mut rng = Rng(0xFACE_B00C);
    for &(v, s) in &[(3u8, 0u8), (2, 1), (0, 2)] {
        let h = hdr(v, s, MS | IS);
        let l = *sfb::long(&h);
        // (last non-zero right line, end[1]): none, line 0, the first and last line of band 5,
        // the middle of band 10 with end[1] two bands higher, and the top line of band 20.
        let cases: [(Option<usize>, usize); 6] = [
            (None, 0),
            (Some(0), 1),
            (Some(l[5] as usize), l[9] as usize),
            (Some(l[6] as usize - 1), l[6] as usize),
            (Some((l[10] + l[11]) as usize / 2), l[12] as usize),
            (Some(l[21] as usize - 1), l[21] as usize),
        ];
        for (last, end1) in cases {
            let what = format!("intensity_starts_after_last_nonzero_right_line {v}/{s} {last:?}");
            let mut c = Case::new(h, Block::Long);
            c.fill_left(&mut rng);
            c.end[1] = end1;
            if let Some(j) = last {
                // Sparse right lines below j, then j itself; zeros from j + 1 to end[1].
                for v in &mut c.xr[1][..j] {
                    if rng.below(4) == 0 {
                        *v = rng.nonzero(1, 1 << 28);
                    }
                }
                c.xr[1][j] = rng.nonzero(1, 1 << 28);
            }
            c.set_long(0..21, |_| rng.below(7) as u8);
            let out = c.run(&what);
            // The band holding the last non-zero line, and all below it, are MS-coded.
            let band_of = |j: usize| (0..22).find(|&b| j < l[b + 1] as usize).unwrap();
            let first_is = last.map_or(0, |j| band_of(j) + 1);
            for b in 0..21 {
                let want = if b < first_is {
                    Coding::Ms
                } else {
                    Coding::Intensity(c.sf.l[b])
                };
                c.expect(&out, long_lines(&h, b), want, &what);
            }
        }
    }
}

#[test]
fn short_block_intensity_per_window() {
    let mut rng = Rng(0x7777_1111);
    for &(v, s) in &[(3u8, 0u8), (2, 0), (0, 2)] {
        for ext in [IS, MS | IS] {
            let h = hdr(v, s, ext);
            let what = format!("short_block_intensity_per_window {v}/{s} ext {ext}");

            // Short: window 0's last non-zero right line is in sfb 4, window 1 has none,
            // window 2's is the top line of sfb 9.
            let mut c = Case::new(h, Block::Short);
            c.fill_left(&mut rng);
            c.set_short(0..12, |b, w| ((b + 2 * w) % 7) as u8);
            c.fill_right(&mut rng, short_lines(&h, 2, 0));
            let r4 = short_lines(&h, 4, 0);
            c.xr[1][r4.start + 1] = rng.nonzero(1, 1 << 28);
            c.fill_right(&mut rng, short_lines(&h, 0, 2));
            let r9 = short_lines(&h, 9, 2);
            c.xr[1][r9.end - 1] = rng.nonzero(1, 1 << 28);
            let out = c.run(&what);
            let first_is = [5, 0, 10];
            for b in 0..12 {
                for w in 0..3 {
                    let want = if b < first_is[w] {
                        fallback(ext)
                    } else {
                        Coding::Intensity(c.sf.s[b][w])
                    };
                    c.expect(&out, short_lines(&h, b, w), want, &what);
                }
            }

            // Mixed, a window with a non-zero short line: the long part is below the bound of
            // every window; window 1 starts above sfb 5, windows 0 and 2 at sfb 3.
            let n_long = sfb::mixed_long_bands(&h);
            let mut c = Case::new(h, Block::Mixed);
            c.fill_left(&mut rng);
            c.set_long(0..n_long, |b| (b % 7) as u8);
            c.set_short(3..12, |b, w| ((b + w) % 7) as u8);
            c.fill_right(&mut rng, long_lines(&h, 1));
            c.xr[1][short_lines(&h, 5, 1).start] = rng.nonzero(1, 1 << 28);
            let out = c.run(&what);
            for b in 0..n_long {
                c.expect(&out, long_lines(&h, b), fallback(ext), &what);
            }
            let first_is = [3, 6, 3];
            for b in 3..12 {
                for w in 0..3 {
                    let want = if b < first_is[w] {
                        fallback(ext)
                    } else {
                        Coding::Intensity(c.sf.s[b][w])
                    };
                    c.expect(&out, short_lines(&h, b, w), want, &what);
                }
            }

            // Mixed, no non-zero short line: the bound is in the long part (above band 1).
            let mut c2 = c.clone();
            c2.xr[1] = [0; 576];
            c2.fill_right(&mut rng, long_lines(&h, 1));
            let out = c2.run(&what);
            for b in 0..n_long {
                let want = if b < 2 {
                    fallback(ext)
                } else {
                    Coding::Intensity(c2.sf.l[b])
                };
                c2.expect(&out, long_lines(&h, b), want, &what);
            }
            for b in 3..12 {
                for w in 0..3 {
                    let want = Coding::Intensity(c2.sf.s[b][w]);
                    c2.expect(&out, short_lines(&h, b, w), want, &what);
                }
            }
        }
    }
}

#[test]
fn top_band_takes_band_below_position() {
    let mut rng = Rng(0x0F0F_1234);
    for ext in [IS, MS | IS] {
        // Long, MPEG-1 and LSF: right lines up to band 18, so bands 19-21 lie above the bound.
        // Band 21's own scalefactor and illegal value are garbage that must not be used.
        for (v, s, ill) in [(3u8, 0u8, 7u8), (2, 0, 3), (0, 2, 3)] {
            for (pos20, coded) in [(2u8, true), (ill, false)] {
                let what = format!("top_band_takes_band_below_position {v}/{s} long ext {ext}");
                let mut c = Case::new(hdr(v, s, ext), Block::Long);
                c.fill_left(&mut rng);
                c.fill_right(&mut rng, 0..long_lines(&c.h, 18).end);
                c.sf.illegal_l[20] = ill;
                c.sf.l[20] = pos20;
                c.sf.l[21] = 5;
                c.sf.illegal_l[21] = 2;
                let out = c.run(&what);
                let want = if coded {
                    Coding::Intensity(pos20)
                } else {
                    fallback(ext)
                };
                c.expect(&out, long_lines(&c.h, 20), want, &what);
                c.expect(&out, long_lines(&c.h, 21), want, &what);
            }
        }

        // Short and mixed, MPEG-1 and LSF: sfb 12 of each window takes sfb 11's position of the
        // same window. Window 0: sfb 11 legal; window 1: sfb 11 illegal; window 2: legal.
        for (v, s, ill) in [(3u8, 0u8, 7u8), (2, 1, 1), (0, 2, 1)] {
            for block in [Block::Short, Block::Mixed] {
                let what = format!("top_band_takes_band_below_position {v}/{s} {block:?} {ext}");
                let mut c = Case::new(hdr(v, s, ext), block);
                c.fill_left(&mut rng);
                c.sf.illegal_s[11] = [ill; 3];
                c.sf.s[11] = [0, ill, if ill == 7 { 5 } else { 0 }];
                c.sf.s[12] = [6, 0, 1];
                c.sf.illegal_s[12] = [0, 2, 0];
                // Right lines: window 0 in sfb 9, window 1 in sfb 3, window 2 none.
                c.fill_right(&mut rng, short_lines(&c.h, 9, 0));
                c.fill_right(&mut rng, short_lines(&c.h, 3, 1));
                let out = c.run(&what);
                for w in 0..3 {
                    let p = c.sf.s[11][w];
                    let want = if p == ill {
                        fallback(ext)
                    } else {
                        Coding::Intensity(p)
                    };
                    c.expect(&out, short_lines(&c.h, 11, w), want, &what);
                    c.expect(&out, short_lines(&c.h, 12, w), want, &what);
                }
            }
        }
    }
}

#[test]
fn top_band_not_intensity_when_band_below_is_below_bound() {
    let mut rng = Rng(0x00C0_FFEE);
    for ext in [IS, MS | IS] {
        // Long, MPEG-1 and LSF: a right line in band 20, none in band 21; band 20's position is
        // legal, but band 20 is below the bound, so band 21 is not intensity-coded.
        for (v, s) in [(3u8, 0u8), (3, 2), (2, 0), (0, 2)] {
            let what = format!("top_band_not_intensity {v}/{s} long ext {ext}");
            let mut c = Case::new(hdr(v, s, ext), Block::Long);
            c.fill_left(&mut rng);
            let r20 = long_lines(&c.h, 20);
            c.xr[1][r20.start] = rng.nonzero(1, 1 << 28);
            c.end[1] = r20.end;
            c.sf.l[20] = 2;
            c.sf.l[21] = 2;
            let out = c.run(&what);
            c.expect(&out, long_lines(&c.h, 21), fallback(ext), &what);
            assert!(
                long_lines(&c.h, 21).all(|i| out[0][i] != 0),
                "{what}: zeroed left"
            );
        }

        // Short and mixed: window 0 has a right line in sfb 11 and none in sfb 12; window 1's
        // last one is in sfb 5; window 2 has one in sfb 12 itself.
        for (v, s) in [(3u8, 0u8), (2, 0), (0, 2)] {
            for block in [Block::Short, Block::Mixed] {
                let what = format!("top_band_not_intensity {v}/{s} {block:?} ext {ext}");
                let mut c = Case::new(hdr(v, s, ext), block);
                c.fill_left(&mut rng);
                c.sf.s[11] = [3, 4, 2];
                c.sf.s[12] = [3, 4, 2];
                c.xr[1][short_lines(&c.h, 11, 0).end - 1] = rng.nonzero(1, 1 << 28);
                c.xr[1][short_lines(&c.h, 5, 1).start] = rng.nonzero(1, 1 << 28);
                c.xr[1][short_lines(&c.h, 12, 2).start] = rng.nonzero(1, 1 << 28);
                let out = c.run(&what);
                c.expect(&out, short_lines(&c.h, 12, 0), fallback(ext), &what);
                c.expect(&out, short_lines(&c.h, 12, 1), Coding::Intensity(4), &what);
                c.expect(&out, short_lines(&c.h, 11, 1), Coding::Intensity(4), &what);
                // Window 2: sfb 12 itself holds the last non-zero line, so it is below the bound.
                c.expect(&out, short_lines(&c.h, 12, 2), fallback(ext), &what);
            }
        }
    }
}
