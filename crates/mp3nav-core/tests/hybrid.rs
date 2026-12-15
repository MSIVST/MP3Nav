//! Layer III hybrid filter bank (ISO/IEC 11172-3 2.4.3.4.10, Annex A; SPEC 4.2, 5): reorder,
//! alias reduction, IMDCT, windows, overlap and frequency inversion, against an f64 model of
//! SPEC 4.2 within 16 Q26 units per output sample.
use core::f64::consts::PI;
use mp3nav_core::header::*;
use mp3nav_core::l3::hybrid::hybrid;
use mp3nav_core::l3::sideinfo::GranuleChannel;
use mp3nav_core::tables::{imdct, sfb};

/// SPEC 5: alias + IMDCT + window + overlap error bound, in Q26 units.
const TOL: f64 = 16.0;

/// SPEC 4.2: the alias-reduction constants c_i.
const C: [f64; 8] = [
    -0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037,
];

/// (version bits, sample-rate index): all nine Layer III sample rates (3 MPEG-1, 2 MPEG-2,
/// 0 MPEG-2.5; index 0, 1, 2).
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

fn hdr(ver: u8, sr: u8) -> Header {
    parse_header([0xFF, 0xE3 | ver << 3, 0x10 | sr << 2, 0x00]).unwrap()
}

/// 44.1 kHz.
fn std_rate() -> Header {
    hdr(3, 0)
}

/// MPEG-2.5 8 kHz.
fn rate_8k() -> Header {
    hdr(0, 2)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// block_type 0 (no window switching).
    Normal,
    /// block_type 1.
    Start,
    /// block_type 2, not mixed.
    Short,
    /// block_type 3.
    Stop,
    /// block_type 2 with mixed_block_flag.
    Mixed,
}
const KINDS: [Kind; 5] = [
    Kind::Normal,
    Kind::Start,
    Kind::Short,
    Kind::Stop,
    Kind::Mixed,
];

fn gc_for(kind: Kind) -> GranuleChannel {
    let (window_switching, block_type, mixed_block) = match kind {
        Kind::Normal => (false, 0, false),
        Kind::Start => (true, 1, false),
        Kind::Short => (true, 2, false),
        Kind::Stop => (true, 3, false),
        Kind::Mixed => (true, 2, true),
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
    /// Uniform in (-bound, bound), bound <= 2^30.
    fn signed(&mut self, bound: i32) -> i32 {
        self.below(2 * bound as u32 - 1) as i32 - (bound - 1)
    }
}

/// A random spectrum: lines from a random decoded end on are 0, and each 18-line block below it
/// takes its own magnitude: zero, |x| < 2^16, 2^24, 2^26, 2^27 or 2^29, the full i32 range, or
/// the extremes. With `loud` false only the classes below 2^27 (|x| < 2.0) are used.
fn spectrum(rng: &mut Rng, loud: bool) -> [i32; 576] {
    let mut xr = [0; 576];
    let end = rng.below(577) as usize;
    let classes = if loud { 8 } else { 5 };
    for chunk in xr[..end].chunks_mut(18) {
        let class = rng.below(classes);
        for v in chunk.iter_mut() {
            *v = match class {
                0 => 0,
                1 => rng.signed(1 << 16),
                2 => rng.signed(1 << 24),
                3 => rng.signed(1 << 26),
                4 => rng.signed(1 << 27),
                5 => rng.signed(1 << 29),
                6 => rng.next() as i32,
                _ => [i32::MIN, i32::MAX, -i32::MAX, 0][rng.below(4) as usize],
            };
        }
    }
    xr
}

fn clamp(v: f64) -> f64 {
    v.clamp(i32::MIN as f64, i32::MAX as f64)
}

/// Long subbands of a mixed block: 2, or 4 at MPEG-2.5 8 kHz (ruling R18). The short part then
/// starts at short sfb 3, which the short band table must agree with.
fn mixed_long_sb(h: &Header) -> usize {
    let n = if h.version == Version::Mpeg25 && h.sample_rate == 8_000 {
        4
    } else {
        2
    };
    assert_eq!(18 * n, 3 * sfb::short(h)[3] as usize);
    n
}

/// The clause's 36-sample windows: normal (block_type 0, and the long part of a mixed block),
/// start (1) and stop (3).
fn window36(kind: Kind, i: usize) -> f64 {
    let long = (PI / 36.0 * (i as f64 + 0.5)).sin();
    match kind {
        Kind::Start => match i {
            0..=17 => long,
            18..=23 => 1.0,
            24..=29 => short_window(i - 18),
            _ => 0.0,
        },
        Kind::Stop => match i {
            0..=5 => 0.0,
            6..=11 => short_window(i - 6),
            12..=17 => 1.0,
            _ => long,
        },
        _ => long,
    }
}

/// The short (block_type 2) window, i = 0..11.
fn short_window(i: usize) -> f64 {
    (PI / 12.0 * (i as f64 + 0.5)).sin()
}

/// SPEC 4.2: x_i = sum_{k < n/2} X_k cos(pi/(2n) (2i + 1 + n/2)(2k + 1)), i = 0..n-1.
fn imdct_f64(x: &[f64]) -> Vec<f64> {
    let n = 2 * x.len();
    (0..n)
        .map(|i| {
            let a = PI / (2 * n) as f64 * (2 * i + 1 + n / 2) as f64;
            x.iter()
                .enumerate()
                .map(|(k, &v)| v * (a * (2 * k + 1) as f64).cos())
                .sum()
        })
        .collect()
}

/// The f64 model of one channel (SPEC 4.2). Each stage that the decoder stores as Q26 i32 is
/// clamped to the i32 range here too (every stage saturates): the alias-reduced lines and the
/// overlap kept for the next granule.
struct Model {
    ov: [[f64; 18]; 32],
}

impl Model {
    fn new() -> Model {
        Model {
            ov: [[0.0; 18]; 32],
        }
    }

    /// One granule: out[t][sb] in Q26 units, clamped, frequency inversion included.
    fn granule(&mut self, xr: &[i32; 576], h: &Header, kind: Kind) -> [[f64; 32]; 18] {
        let mut x: Vec<f64> = xr.iter().map(|&v| v as f64).collect();
        let n_long = match kind {
            Kind::Short => 0,
            Kind::Mixed => mixed_long_sb(h),
            _ => 32,
        };
        // Reorder the short part: band b, window w, line k of the band goes to 3 s[b] + 3k + w,
        // so subband sb holds frequencies 6 sb.. 6 sb + 5 of the three windows, interleaved.
        // The long part of a mixed block (short sfb 0-2's span) is not reordered.
        if n_long < 32 {
            let s = sfb::short(h);
            let src = x.clone();
            let first = if kind == Kind::Mixed { 3 } else { 0 };
            for b in first..13 {
                let (lo, width) = (s[b] as usize, (s[b + 1] - s[b]) as usize);
                for w in 0..3 {
                    for k in 0..width {
                        x[3 * lo + 3 * k + w] = src[3 * lo + w * width + k];
                    }
                }
            }
        }
        // Alias reduction between subbands sb - 1 and sb of the long part.
        for sb in 1..n_long {
            for (i, &c) in C.iter().enumerate() {
                let cs = 1.0 / (1.0 + c * c).sqrt();
                let ca = c * cs;
                let (u, d) = (18 * sb - 1 - i, 18 * sb + i);
                let (bu, bd) = (x[u], x[d]);
                x[u] = clamp(bu * cs - bd * ca);
                x[d] = clamp(bd * cs + bu * ca);
            }
        }
        let mut out = [[0.0; 32]; 18];
        for sb in 0..32 {
            let sub = &x[18 * sb..18 * sb + 18];
            let mut z = [0.0; 36];
            if sb < n_long {
                let wk = if kind == Kind::Mixed {
                    Kind::Normal
                } else {
                    kind
                };
                for (i, v) in imdct_f64(sub).into_iter().enumerate() {
                    z[i] = v * window36(wk, i);
                }
            } else {
                // Three 12-point IMDCTs, windowed, at offsets 6, 12 and 18.
                for w in 0..3 {
                    let xw: Vec<f64> = (0..6).map(|k| sub[3 * k + w]).collect();
                    for (i, v) in imdct_f64(&xw).into_iter().enumerate() {
                        z[6 + 6 * w + i] += v * short_window(i);
                    }
                }
            }
            for t in 0..18 {
                let v = z[t] + self.ov[sb][t];
                // Frequency inversion: odd time samples of odd subbands.
                out[t][sb] = clamp(if sb % 2 == 1 && t % 2 == 1 { -v } else { v });
                self.ov[sb][t] = clamp(z[18 + t]);
            }
        }
        out
    }
}

/// Runs the decoder's stage on a copy of `xr`; every output starts as junk.
fn run(xr: &[i32; 576], kind: Kind, h: &Header, ov: &mut [[i32; 18]; 32]) -> [[i32; 32]; 18] {
    let mut x = *xr;
    let mut out = [[0x5A5A_5A5A; 32]; 18];
    hybrid(&mut x, &gc_for(kind), h, ov, &mut out);
    out
}

/// Every output sample and the kept overlap within TOL of the model; returns the worst error.
fn check(
    got: &[[i32; 32]; 18],
    ov: &[[i32; 18]; 32],
    want: &[[f64; 32]; 18],
    model: &Model,
    what: &dyn Fn() -> String,
) -> f64 {
    let mut worst = 0.0f64;
    for t in 0..18 {
        for sb in 0..32 {
            let (g, w) = (got[t][sb], want[t][sb]);
            let e = (g as f64 - w).abs();
            assert!(e <= TOL, "{}: out[{t}][{sb}] = {g}, want {w}", what());
            worst = worst.max(e);
            let (g, w) = (ov[sb][t], model.ov[sb][t]);
            let e = (g as f64 - w).abs();
            assert!(e <= TOL, "{}: overlap[{sb}][{t}] = {g}, want {w}", what());
            worst = worst.max(e);
        }
    }
    worst
}

/// Decoder and model side by side for one channel.
struct Pair {
    h: Header,
    ov: [[i32; 18]; 32],
    model: Model,
}

impl Pair {
    fn new(h: Header) -> Pair {
        Pair {
            h,
            ov: [[0; 18]; 32],
            model: Model::new(),
        }
    }

    /// One granule through both; asserts the match and returns (output, worst error).
    fn step(
        &mut self,
        xr: &[i32; 576],
        kind: Kind,
        what: &dyn Fn() -> String,
    ) -> ([[i32; 32]; 18], f64) {
        let got = run(xr, kind, &self.h, &mut self.ov);
        let want = self.model.granule(xr, &self.h, kind);
        let worst = check(&got, &self.ov, &want, &self.model, &|| {
            format!("{} {kind:?}", what())
        });
        (got, worst)
    }
}

/// Value an output sample takes from the overlap alone: frequency inversion of odd time samples
/// in odd subbands, saturating.
fn from_overlap(ov: &[[i32; 18]; 32], t: usize, sb: usize) -> i32 {
    if sb % 2 == 1 && t % 2 == 1 {
        ov[sb][t].saturating_neg()
    } else {
        ov[sb][t]
    }
}

#[test]
fn long_block_matches_model() {
    let mut rng = Rng(0x1357_9BDF);
    for loud in [false, true] {
        let mut worst = 0.0f64;
        for (v, s) in [(3, 0), (2, 1), (0, 2)] {
            let mut p = Pair::new(hdr(v, s));
            let rate = p.h.sample_rate;
            for g in 0..40 {
                let xr = spectrum(&mut rng, loud);
                let what = || format!("rate {rate} loud {loud} granule {g}");
                worst = worst.max(p.step(&xr, Kind::Normal, &what).1);
            }
        }
        println!("long_block_matches_model: loud {loud}: worst error {worst:.2} Q26 units");
    }
}

#[test]
fn start_short_stop_windows() {
    use Kind::*;
    let mut rng = Rng(0x2468_ACE0);
    let seq = [
        Normal, Start, Short, Short, Stop, Normal, Start, Stop, Start, Short, Stop,
    ];
    let mut worst = 0.0f64;
    for (v, s) in RATES {
        let mut p = Pair::new(hdr(v, s));
        let rate = p.h.sample_rate;
        for loud in [false, true] {
            for (g, &kind) in seq.iter().enumerate() {
                let xr = spectrum(&mut rng, loud);
                let before = p.ov;
                let what = || format!("rate {rate} loud {loud} granule {g}");
                let (out, w) = p.step(&xr, kind, &what);
                worst = worst.max(w);
                for sb in 0..32 {
                    // Stop and short windows are 0 over z_0..z_5: those outputs are the overlap.
                    if kind == Stop || kind == Short {
                        for (t, row) in out.iter().enumerate().take(6) {
                            let want = from_overlap(&before, t, sb);
                            assert_eq!(row[sb], want, "{} {t} {sb}", what());
                        }
                    }
                    // Start and short windows are 0 over z_30..z_35: nothing is kept there.
                    if kind == Start || kind == Short {
                        assert_eq!(p.ov[sb][12..], [0; 6], "{} sb {sb}", what());
                    }
                }
            }
        }
    }
    println!("start_short_stop_windows: worst error {worst:.2} Q26 units");
}

#[test]
fn mixed_block() {
    let mut rng = Rng(0x0BAD_F00D);
    let mut worst = 0.0f64;
    for (v, s) in RATES {
        let h = hdr(v, s);
        let n = mixed_long_sb(&h);
        let what = |x: &str| format!("rate {} ({n} long subbands): {x}", h.sample_rate);

        // Random spectra, mixed after mixed, long and short granules.
        let mut p = Pair::new(h);
        let seq = [
            Kind::Mixed,
            Kind::Mixed,
            Kind::Normal,
            Kind::Mixed,
            Kind::Short,
            Kind::Mixed,
        ];
        for (g, kind) in seq.into_iter().enumerate() {
            for loud in [false, true] {
                let xr = spectrum(&mut rng, loud);
                let at = || what(&format!("granule {g} loud {loud}"));
                worst = worst.max(p.step(&xr, kind, &at).1);
            }
        }

        // An impulse on line `line` alone, from silence: the set of subbands with output.
        let reach = |kind: Kind, line: usize| -> Vec<usize> {
            let mut xr = [0; 576];
            xr[line] = 1 << 26;
            let mut p = Pair::new(h);
            let out = p
                .step(&xr, kind, &|| what(&format!("impulse at line {line}")))
                .0;
            (0..32)
                .filter(|&sb| (0..18).any(|t| out[t][sb] != 0) || p.ov[sb] != [0; 18])
                .collect()
        };
        // Alias reduction runs between the long subbands (0/1; 1/2 and 2/3 too at 8 kHz) ...
        assert_eq!(reach(Kind::Mixed, 17), [0, 1], "{}", what("line 17"));
        if n == 4 {
            assert_eq!(reach(Kind::Mixed, 35), [1, 2], "{}", what("line 35"));
            assert_eq!(reach(Kind::Mixed, 53), [2, 3], "{}", what("line 53"));
        }
        // ... but not between the long and the short part, as it would in a long block.
        let top = 18 * n - 1;
        assert_eq!(
            reach(Kind::Mixed, top),
            [n - 1],
            "{}",
            what("top long line")
        );
        assert_eq!(
            reach(Kind::Mixed, top + 1),
            [n],
            "{}",
            what("first short line")
        );
        assert_eq!(
            reach(Kind::Normal, top),
            [n - 1, n],
            "{}",
            what("long block, top line")
        );

        // The long part is not reordered: below the last alias span of the long part a mixed
        // block gives exactly what a normal long block gives.
        let mut xr = [0; 576];
        for v in &mut xr[..18 * n - 8] {
            *v = rng.signed(1 << 27);
        }
        let (mut ov_m, mut ov_l) = ([[0; 18]; 32], [[0; 18]; 32]);
        let mixed = run(&xr, Kind::Mixed, &h, &mut ov_m);
        let long = run(&xr, Kind::Normal, &h, &mut ov_l);
        assert_eq!(mixed, long, "{}", what("long part"));
        assert_eq!(ov_m, ov_l, "{}", what("long part overlap"));
        assert!(
            mixed.iter().any(|row| row[0] != 0),
            "{}",
            what("long part is silent")
        );

        // The short part is reordered: short sfb 3, window 0, first line is subband n, window 0,
        // which reaches z_6..z_17 only; the same line of window 1 reaches z_12..z_23 only.
        let width = (sfb::short(&h)[4] - sfb::short(&h)[3]) as usize;
        for (w, line) in [(0, 18 * n), (1, 18 * n + width)] {
            let mut xr = [0; 576];
            xr[line] = 1 << 26;
            let mut p = Pair::new(h);
            let out = p
                .step(&xr, Kind::Mixed, &|| what(&format!("short window {w}")))
                .0;
            for sb in 0..32 {
                for t in 0..18 {
                    let z = 6 * (w + 1);
                    let live_out = sb == n && t >= z;
                    let live_ov = sb == n && t + 18 < z + 12;
                    assert_eq!(
                        out[t][sb] != 0,
                        live_out,
                        "{} out {t} {sb}",
                        what("short window")
                    );
                    assert_eq!(
                        p.ov[sb][t] != 0,
                        live_ov,
                        "{} ov {sb} {t}",
                        what("short window")
                    );
                }
            }
        }
    }
    println!("mixed_block: worst error {worst:.2} Q26 units");
}

#[test]
fn overlap_all_block_type_pairs() {
    let mut rng = Rng(0xC0FF_EE11);
    let mut worst = 0.0f64;
    for (v, s) in [(3, 0), (2, 1), (0, 2)] {
        let h = hdr(v, s);
        for a in KINDS {
            for b in KINDS {
                for trial in 0..4 {
                    let loud = trial % 2 == 1;
                    let mut p = Pair::new(h);
                    let what = || format!("rate {} {a:?} -> {b:?} trial {trial}", h.sample_rate);
                    // A first granule so that `a` starts from a non-zero overlap.
                    p.step(&spectrum(&mut rng, loud), Kind::Normal, &what);
                    p.step(&spectrum(&mut rng, loud), a, &what);
                    worst = worst.max(p.step(&spectrum(&mut rng, loud), b, &what).1);
                }
            }
        }
    }
    println!("overlap_all_block_type_pairs: worst error {worst:.2} Q26 units");
}

#[test]
fn frequency_inversion() {
    // Silence: every output is the overlap, negated in odd time slots of odd subbands
    // (saturating: i32::MIN becomes i32::MAX), and the overlap is emptied.
    let h = std_rate();
    let mut rng = Rng(0x5EED_1234);
    for kind in KINDS {
        let mut ov = [[0; 18]; 32];
        for (sb, row) in ov.iter_mut().enumerate() {
            for (t, v) in row.iter_mut().enumerate() {
                *v = match (sb + t) % 5 {
                    0 => i32::MIN,
                    1 => i32::MAX,
                    _ => rng.next() as i32,
                };
            }
        }
        let before = ov;
        let out = run(&[0; 576], kind, &h, &mut ov);
        for (t, row) in out.iter().enumerate() {
            for (sb, &v) in row.iter().enumerate() {
                assert_eq!(v, from_overlap(&before, t, sb), "{kind:?} out[{t}][{sb}]");
            }
        }
        assert_eq!(ov, [[0; 18]; 32], "{kind:?}");
    }

    // Random spectra: the model's sign pattern, and the inversion is visible (odd/odd outputs
    // are far from the uninverted value).
    for kind in KINDS {
        let mut p = Pair::new(h);
        let mut flipped = 0;
        for g in 0..6 {
            let xr = spectrum(&mut rng, false);
            let (out, _) = p.step(&xr, kind, &|| format!("granule {g}"));
            for t in (1..18).step_by(2) {
                for sb in (1..32).step_by(2) {
                    flipped += (out[t][sb].unsigned_abs() > 1 << 16) as u32;
                }
            }
        }
        assert!(
            flipped > 100,
            "{kind:?}: only {flipped} large odd/odd outputs"
        );
    }
}

#[test]
fn alias_coefficients() {
    // cs_i = 1/sqrt(1 + c_i^2), ca_i = c_i/sqrt(1 + c_i^2), Q31, rounded to nearest.
    for (i, &c) in C.iter().enumerate() {
        let cs = 1.0 / (1.0 + c * c).sqrt();
        let ca = c / (1.0 + c * c).sqrt();
        assert_eq!(imdct::CS[i], (cs * 2f64.powi(31)).round() as i32, "cs[{i}]");
        assert_eq!(imdct::CA[i], (ca * 2f64.powi(31)).round() as i32, "ca[{i}]");
    }
    // Each butterfly in the decoder: the pair of lines 18 sb - 1 - i, 18 sb + i, alone, in a
    // long block, against the model.
    let h = std_rate();
    let mut rng = Rng(0xA11A_5ED0);
    for sb in 1..32 {
        for i in 0..8 {
            let mut xr = [0; 576];
            xr[18 * sb - 1 - i] = rng.signed(1 << 27);
            xr[18 * sb + i] = rng.signed(1 << 27);
            let mut p = Pair::new(h);
            p.step(&xr, Kind::Normal, &|| format!("butterfly sb {sb} i {i}"));
        }
    }
}

#[test]
fn extremes_saturate_not_wrap() {
    let h8 = rate_8k();
    for h in [std_rate(), h8] {
        for kind in KINDS {
            let mut p = Pair::new(h);
            let what = |x: &str| format!("rate {} {kind:?}: {x}", h.sample_rate);
            // Full-scale constant and alternating spectra, granule after granule.
            for (name, f) in [
                ("all MIN", (|_| i32::MIN) as fn(usize) -> i32),
                ("all MAX", |_| i32::MAX),
                (
                    "alternating",
                    |i| if i % 2 == 0 { i32::MAX } else { i32::MIN },
                ),
                ("pairs", |i| if i % 4 < 2 { -i32::MAX } else { i32::MAX }),
            ] {
                let xr: [i32; 576] = core::array::from_fn(f);
                p.step(&xr, kind, &|| what(name));
            }
            // An overlap at the extremes plus a spectrum pushing the same way.
            p.ov = [[i32::MIN; 18]; 32];
            p.model.ov = [[i32::MIN as f64; 18]; 32];
            p.step(&[i32::MIN; 576], kind, &|| what("overlap MIN"));
        }
    }
    // Spectra that drive one IMDCT output to its largest value: every coefficient at magnitude
    // `mag` with the sign of its cosine. Magnitudes just below the decoder's fast-path limit
    // (|x| < 2^26, PROVENANCE.md), at it, below 2^27 (where an i32 path would overflow), above
    // and at full scale.
    for h in [std_rate(), h8] {
        for mag in [(1 << 26) - 3, 1 << 26, (1 << 27) - 3, 1 << 29, i32::MAX] {
            // Long: subband 1 alone. With silent neighbours alias reduction only scales the lines
            // it touches by cs, so those are given mag / cs.
            for i in 0..36 {
                let mut xr = [0; 576];
                for (k, x) in xr[18..36].iter_mut().enumerate() {
                    let c = (PI / 72.0 * (2 * i + 19) as f64 * (2 * k + 1) as f64).cos();
                    let cs = match k {
                        0..=7 => cs_f64(k),
                        10..=17 => cs_f64(17 - k),
                        _ => 1.0,
                    };
                    let m = clamp((mag as f64 / cs).round()) as i32;
                    *x = if c >= 0.0 { m } else { -m };
                }
                Pair::new(h).step(&xr, Kind::Normal, &|| {
                    format!("long row {i} magnitude {mag}")
                });
            }
            // Short: output i of every 12-point IMDCT of every subband and window.
            for i in 0..12 {
                let xr: [i32; 576] = core::array::from_fn(|line| {
                    let (_, _, k) = short_position(&h, line);
                    let c = (PI / 24.0 * (2 * i + 7) as f64 * (2 * k + 1) as f64).cos();
                    if c >= 0.0 { mag } else { -mag }
                });
                Pair::new(h).step(&xr, Kind::Short, &|| {
                    format!("short row {i} magnitude {mag}")
                });
            }
        }
    }
}

fn cs_f64(i: usize) -> f64 {
    1.0 / (1.0 + C[i] * C[i]).sqrt()
}

/// Where line `line` of a short block (before reordering) goes: (subband, window, k), k = 0..5
/// its place in that window's 12-point IMDCT input.
fn short_position(h: &Header, line: usize) -> (usize, usize, usize) {
    let s = sfb::short(h);
    let b = (0..13).find(|&b| line < 3 * s[b + 1] as usize).unwrap();
    let width = (s[b + 1] - s[b]) as usize;
    let off = line - 3 * s[b] as usize;
    let f = s[b] as usize + off % width;
    (f / 6, off / width, f % 6)
}
