//! Polyphase synthesis (ISO/IEC 11172-3 Annex A.2; SPEC 4.2, 4.4, 5): the window D, and PCM
//! output against an f64 model of Annex A with the same D, stride, saturation and reset.
use core::array::from_fn;
use core::f64::consts::PI;
use mp3nav_core::synth::Synth;
use mp3nav_core::tables::window::D;

/// Q26 full scale (1.0).
const ONE: i32 = 1 << 26;

/// Written before every `slot` call, so every compared sample must have been written.
const JUNK: i16 = 0x5A5A;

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
    fn slot(&mut self, bound: i32) -> [i32; 32] {
        from_fn(|_| self.signed(bound))
    }
}

/// Annex A.2 (Figure A.2) for one channel in f64, with the decoder's D: shift V by 64, matrix
/// V_i = sum_k cos((16 + i)(2k + 1) pi/64) S_k, build U, window by D, sum 16 values per output.
struct Model {
    v: Vec<f64>,
    n: Vec<[f64; 32]>,
}

impl Model {
    fn new() -> Self {
        let n = (0..64)
            .map(|i| from_fn(|k| ((16 + i) as f64 * (2 * k + 1) as f64 * PI / 64.0).cos()))
            .collect();
        Model {
            v: vec![0.0; 1024],
            n,
        }
    }

    /// One slot of Q26 subband samples to 32 outputs, unrounded and unclamped, in LSB
    /// (full scale x 32768).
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
            let sum: f64 = (0..16)
                .map(|i| u[j + 32 * i] * D[j + 32 * i] as f64 / 65536.0)
                .sum();
            sum * 32768.0
        })
    }
}

/// One slot through `synth` with stride 1.
fn run(synth: &mut Synth, s: &[i32; 32]) -> [i16; 32] {
    let mut pcm = [JUNK; 32];
    synth.slot(s, &mut pcm, 1);
    pcm
}

#[test]
fn window_symmetry() {
    for i in 1..512 {
        let want = if i % 64 != 0 { -D[i] } else { D[i] };
        assert_eq!(D[512 - i], want, "D[{}] vs D[{i}]", 512 - i);
    }
}

#[test]
fn window_peak() {
    // 1.144989014 x 65536.
    assert_eq!(D[256], 75038);
}

/// Rounded PCM against exact x 32768 (unrounded), over the samples whose exact value is
/// representable (in -32768..=32767, so the correct PCM is a rounding, not a saturation).
/// |S| <= 1.0 throughout; the bound steps 1.0, 1/2, ..., 1/32 every 50 slots, since at 1.0 in
/// all 32 subbands three quarters of the outputs lie beyond full scale.
#[test]
fn matches_annex_a() {
    let (mut synth, mut model, mut rng) = (Synth::new(), Model::new(), Rng(0x1234_5678));
    let (mut n, mut sum2, mut max) = (0usize, 0.0f64, 0.0f64);
    for t in 0..2000 {
        let s = rng.slot(ONE >> (t / 50 % 6));
        let pcm = run(&mut synth, &s);
        for (&p, &e) in pcm.iter().zip(&model.slot(&s)) {
            if (-32768.0..=32767.0).contains(&e) {
                let d = p as f64 - e;
                sum2 += d * d;
                max = max.max(d.abs());
                n += 1;
            }
        }
    }
    let rms = (sum2 / n as f64).sqrt();
    println!("matches_annex_a: {n} samples, RMS {rms:.4}, max {max:.4}");
    assert!(n >= 40_000, "only {n} representable samples");
    assert!(
        rms <= 0.30 && max <= 0.6,
        "RMS {rms}, max {max} over {n} samples"
    );
}

#[test]
fn stride_two_interleaves() {
    let mut rng = Rng(7);
    let (mut l, mut r, mut l1, mut r1) = (Synth::new(), Synth::new(), Synth::new(), Synth::new());
    for _ in 0..40 {
        let (sl, sr) = (rng.slot(ONE / 4), rng.slot(ONE / 4));
        // 31 x 2 + 1 = 63 samples per channel suffice; element 64 must stay untouched.
        let mut inter = [JUNK; 65];
        l.slot(&sl, &mut inter[..63], 2);
        r.slot(&sr, &mut inter[1..64], 2);
        let (a, b) = (run(&mut l1, &sl), run(&mut r1, &sr));
        assert_ne!(a, b, "different channels give different PCM");
        for i in 0..32 {
            assert_eq!(inter[2 * i], a[i], "left sample {i}");
            assert_eq!(inter[2 * i + 1], b[i], "right sample {i}");
        }
        assert_eq!(inter[64], JUNK, "past the last sample");
    }
}

/// Strides other than 1 and 2 (their own code path in `slot`) write the stride-1 samples at
/// multiples of the stride, into exactly 31 x stride + 1 samples, and nothing between them.
#[test]
fn other_strides_write_the_stride_one_samples() {
    let mut rng = Rng(11);
    for stride in [3, 4, 7] {
        let (mut a, mut a1) = (Synth::new(), Synth::new());
        for _ in 0..20 {
            let s = rng.slot(ONE / 4);
            let mut pcm = vec![JUNK; 31 * stride + 2];
            a.slot(&s, &mut pcm[..31 * stride + 1], stride);
            let want = run(&mut a1, &s);
            for (i, &p) in pcm.iter().enumerate() {
                let written = i % stride == 0 && i / stride < 32;
                let expect = if written { want[i / stride] } else { JUNK };
                assert_eq!(p, expect, "stride {stride}, sample {i}");
            }
        }
    }
}

/// Ruling R24: a stride of 0 (or one whose 31 x stride overflows) or a slice shorter than
/// 31 x stride + 1 (one sample short included) is refused without a panic: the slice stays
/// untouched and the state unchanged, so the next 17 slots give the same PCM as on a twin that
/// never saw the bad call.
#[test]
fn bad_pcm_is_refused() {
    let mut rng = Rng(42);
    for (len, stride) in [(62, 2), (31, 1), (0, 1), (64, 0), (64, usize::MAX)] {
        let (mut a, mut twin) = (Synth::new(), Synth::new());
        for _ in 0..5 {
            let s = rng.slot(ONE / 4);
            run(&mut a, &s);
            run(&mut twin, &s);
        }
        let mut pcm = vec![JUNK; len];
        a.slot(&rng.slot(ONE / 4), &mut pcm, stride);
        assert!(
            pcm.iter().all(|&p| p == JUNK),
            "len {len}, stride {stride}: written"
        );
        for _ in 0..17 {
            let s = rng.slot(ONE / 4);
            assert_eq!(
                run(&mut a, &s),
                run(&mut twin, &s),
                "len {len}, stride {stride}"
            );
        }
    }
}

fn saturated(p: i16) -> bool {
    p == i16::MAX || p == i16::MIN
}

#[test]
fn synth_saturates_not_wraps() {
    let (mut synth, mut model) = (Synth::new(), Model::new());
    let mut s = [0; 32];
    s[0] = 8 * ONE;
    let (mut prev, mut count) = (0i16, 0);
    for t in 0..20 {
        let pcm = run(&mut synth, &s);
        for (j, (&p, &e)) in pcm.iter().zip(&model.slot(&s)).enumerate() {
            assert!((-32768..=32767).contains(&(p as i32)));
            let flip = saturated(p) && saturated(prev) && p != prev;
            assert!(!flip, "sign flip at slot {t} sample {j}");
            // Beyond full scale the PCM is the limit of the exact value's sign; within, a rounding.
            let want = e.clamp(-32768.0, 32767.0);
            assert!(
                (p as f64 - want).abs() <= 0.6,
                "slot {t} sample {j}: {p}, exact {e}"
            );
            count += saturated(p) as usize;
            prev = p;
        }
    }
    // The model reaches +8.0 (DC gain 1) after a few slots: most samples saturate.
    assert!(count >= 14 * 32, "only {count} saturated samples");
}

/// Slots with |S| up to 3.5 (the DCT's block shift; no stored value clamps since
/// 32 x 3.5 < 128): rounding within range, the limit of the exact sign beyond. Then extreme
/// slots (i32::MIN/MAX, which clamp stored values) must not overflow, and 16 zero slots
/// flush the history to exact silence.
#[test]
fn loud_slots_saturate_with_reference_sign() {
    let (mut synth, mut model, mut rng) = (Synth::new(), Model::new(), Rng(0xC0FFEE));
    for t in 0..500 {
        let s = rng.slot(7 * ONE / 2);
        let pcm = run(&mut synth, &s);
        for (j, (&p, &e)) in pcm.iter().zip(&model.slot(&s)).enumerate() {
            let want = e.clamp(-32768.0, 32767.0);
            assert!(
                (p as f64 - want).abs() <= 0.6,
                "slot {t} sample {j}: {p}, exact {e}"
            );
        }
    }
    for _ in 0..64 {
        let s = from_fn(|_| match rng.next() % 4 {
            0 => i32::MIN,
            1 => i32::MAX,
            2 => rng.next() as i32,
            _ => 0,
        });
        run(&mut synth, &s);
    }
    for _ in 0..15 {
        run(&mut synth, &[0; 32]);
    }
    assert_eq!(run(&mut synth, &[0; 32]), [0; 32]);
}

#[test]
fn reset_clears_history() {
    let mut rng = Rng(99);
    let mut a = Synth::new();
    for _ in 0..10 {
        run(&mut a, &rng.slot(ONE / 4));
    }
    // The history matters: the same slot gives other PCM than on a fresh synth.
    let s = rng.slot(ONE / 4);
    assert_ne!(run(&mut a, &s), run(&mut Synth::new(), &s));
    a.reset();
    let mut fresh = Synth::new();
    for _ in 0..20 {
        let s = rng.slot(ONE / 4);
        assert_eq!(run(&mut a, &s), run(&mut fresh, &s));
    }
}
