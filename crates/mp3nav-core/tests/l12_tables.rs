//! Layer I/II tables and requantisation (SPEC 4.3, 5).
use mp3nav_core::header::*;
use mp3nav_core::l12::requant::dequantize;
use mp3nav_core::l12::tables::*;

const A: [u32; 15] = [
    3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535,
];
const B: [u32; 15] = [
    3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65535,
];
const C: [u32; 7] = [3, 5, 7, 9, 15, 31, 65535];
const D: [u32; 3] = [3, 5, 65535];
const E: [u32; 15] = [
    3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767,
];
const F: [u32; 7] = [3, 5, 9, 15, 31, 63, 127];
const G: [u32; 15] = [
    3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383,
];
const H: [u32; 3] = [3, 5, 9];

type Row = (&'static [u32], u32);
const RA: Row = (&A, 4);
const RB: Row = (&B, 4);
const RC: Row = (&C, 3);
const RD: Row = (&D, 2);
const RE: Row = (&E, 4);
const RF: Row = (&F, 3);
const RG: Row = (&G, 4);
const RH: Row = (&H, 2);

fn hdr(version: Version, sample_rate: u32, kbps: u32, mode: Mode) -> Header {
    Header {
        version,
        layer: Layer::II,
        protected: false,
        bitrate: kbps * 1000,
        sample_rate,
        padding: false,
        mode,
        mode_extension: 0,
        emphasis: 0,
        frame_len: 0,
    }
}

fn expand(runs: &[(Row, usize)]) -> Vec<Row> {
    runs.iter()
        .flat_map(|&(r, n)| std::iter::repeat(r).take(n))
        .collect()
}

#[test]
fn layer2_rows_match_spec() {
    let cases: [(Header, Vec<Row>); 5] = [
        (
            hdr(Version::Mpeg1, 44_100, 128, Mode::Stereo),
            expand(&[(RA, 3), (RB, 8), (RC, 12), (RD, 4)]),
        ),
        (
            hdr(Version::Mpeg1, 44_100, 192, Mode::Stereo),
            expand(&[(RA, 3), (RB, 8), (RC, 12), (RD, 7)]),
        ),
        (
            hdr(Version::Mpeg1, 44_100, 64, Mode::Stereo),
            expand(&[(RE, 2), (RF, 6)]),
        ),
        (
            hdr(Version::Mpeg1, 32_000, 64, Mode::Stereo),
            expand(&[(RE, 2), (RF, 10)]),
        ),
        (
            hdr(Version::Mpeg2, 24_000, 160, Mode::Stereo),
            expand(&[(RG, 4), (RF, 7), (RH, 19)]),
        ),
    ];
    for (h, rows) in &cases {
        let t = layer2_table(h);
        assert_eq!(t.sblimit, rows.len());
        for sb in 0..40 {
            match rows.get(sb) {
                Some(&(levels, nbal)) => {
                    assert_eq!(t.nbal(sb), nbal);
                    assert!(t.quant(sb, 0).is_none());
                    for i in 1..(1u32 << nbal) {
                        let q = t.quant(sb, i).unwrap();
                        assert_eq!(q.levels, levels[i as usize - 1], "sb {sb} index {i}");
                    }
                    assert!(t.quant(sb, 1 << nbal).is_none());
                }
                None => {
                    assert_eq!(t.nbal(sb), 0);
                    assert!(t.quant(sb, 1).is_none());
                }
            }
        }
    }
}

#[test]
fn layer2_table_selection() {
    use Mode::*;
    use Version::*;
    let cases = [
        (Mpeg1, 44_100, 128, Stereo, 27),
        (Mpeg1, 44_100, 192, Stereo, 30),
        (Mpeg1, 44_100, 192, JointStereo, 30),
        (Mpeg1, 44_100, 96, DualChannel, 8),
        (Mpeg1, 44_100, 96, Stereo, 8),
        (Mpeg1, 44_100, 32, Stereo, 8),
        (Mpeg1, 44_100, 56, Mono, 27),
        (Mpeg1, 44_100, 80, Mono, 27),
        (Mpeg1, 44_100, 96, Mono, 30),
        (Mpeg1, 44_100, 384, Mono, 30),
        (Mpeg1, 48_000, 192, Stereo, 27),
        (Mpeg1, 48_000, 96, Mono, 27),
        (Mpeg1, 48_000, 64, Stereo, 8),
        (Mpeg1, 32_000, 64, Stereo, 12),
        (Mpeg1, 32_000, 48, Mono, 12),
        (Mpeg1, 32_000, 112, Mono, 30),
        (Mpeg2, 24_000, 160, Stereo, 30),
        (Mpeg25, 8_000, 8, Mono, 30),
    ];
    for (v, sr, kbps, m, want) in cases {
        assert_eq!(
            layer2_table(&hdr(v, sr, kbps, m)).sblimit,
            want,
            "{v:?} {sr} {kbps} {m:?}"
        );
    }
}

#[test]
fn quant_codewords() {
    let q = |levels: u32| {
        // Find a table/index carrying `levels`.
        for h in [
            hdr(Version::Mpeg1, 44_100, 128, Mode::Stereo),
            hdr(Version::Mpeg1, 44_100, 64, Mode::Stereo),
            hdr(Version::Mpeg2, 24_000, 160, Mode::Stereo),
        ] {
            let t = layer2_table(&h);
            for i in 1..16 {
                if let Some(q) = t.quant(0, i) {
                    if q.levels == levels {
                        return q;
                    }
                }
            }
        }
        panic!("levels {levels} not found");
    };
    assert_eq!(
        q(3),
        Quant {
            levels: 3,
            bits: 5,
            grouped: true
        }
    );
    assert_eq!(
        q(5),
        Quant {
            levels: 5,
            bits: 7,
            grouped: true
        }
    );
    assert_eq!(
        q(9),
        Quant {
            levels: 9,
            bits: 10,
            grouped: true
        }
    );
    for k in 3..=16u32 {
        let l = (1 << k) - 1;
        // 3 and 5 levels are the only grouped rows besides 9; 2^k-1 for k >= 3 is ungrouped.
        let rows_have = [
            &A[..],
            &B[..],
            &C[..],
            &D[..],
            &E[..],
            &F[..],
            &G[..],
            &H[..],
        ]
        .iter()
        .any(|r| r.contains(&l));
        if rows_have {
            assert_eq!(
                q(l),
                Quant {
                    levels: l,
                    bits: k,
                    grouped: false
                }
            );
        }
    }
}

#[test]
fn layer1_quant_range() {
    assert_eq!(
        layer1_quant(1),
        Some(Quant {
            levels: 3,
            bits: 2,
            grouped: false
        })
    );
    assert_eq!(
        layer1_quant(14),
        Some(Quant {
            levels: 32767,
            bits: 15,
            grouped: false
        })
    );
    assert_eq!(layer1_quant(0), None);
    assert_eq!(layer1_quant(15), None);
    assert_eq!(layer1_quant(16), None);
}

fn all_levels() -> Vec<(u32, Option<Quant>)> {
    let mut v: Vec<u32> = [
        &A[..],
        &B[..],
        &C[..],
        &D[..],
        &E[..],
        &F[..],
        &G[..],
        &H[..],
    ]
    .concat();
    v.extend((1..=14).map(|a| (1u32 << (a + 1)) - 1));
    v.sort();
    v.dedup();
    v.into_iter().map(|l| (l, None)).collect()
}

#[test]
fn dequantize_matches_f64() {
    let one = (1u64 << 26) as f64;
    for (l, _) in all_levels() {
        let grouped = matches!(l, 3 | 5 | 9);
        let bits = match l {
            3 => 5,
            5 => 7,
            9 => 10,
            _ => 0,
        };
        let vmax = if grouped {
            (l - 1).max(((1u32 << bits) - 1) / (l * l))
        } else {
            l
        };
        for i in 0..=63u32 {
            for v in 0..=vmax {
                let exact = (2.0 * v as f64 - (l as f64 - 1.0)) / l as f64
                    * 2f64.powf(1.0 - i as f64 / 3.0);
                let got = dequantize(v, l, i) as f64 / one;
                assert!(
                    (got - exact).abs() <= 4.0 / one,
                    "v {v} L {l} i {i}: {got} vs {exact}"
                );
            }
        }
    }
}

#[test]
fn dequantize_exact_points() {
    for (l, _) in all_levels() {
        for i in 0..=63 {
            assert_eq!(dequantize((l - 1) / 2, l, i), 0, "L {l}");
        }
    }
    let one = (1u64 << 26) as f64;
    let want = (4.0 / 3.0 * one).round() as i32;
    assert!((dequantize(2, 3, 0) - want).abs() <= 4);
    let want = (65534.0 / 65535.0 * one).round() as i32;
    assert!((dequantize(65534, 65535, 3) - want).abs() <= 4);
}

#[test]
fn dequantize_never_panics() {
    // Index 63 decodes (2^-20, SPEC 4.3, ledger R9); only indices above it give 0.
    for scf in [64, 65, 255, u32::MAX] {
        assert_eq!(dequantize(1, 7, scf), 0);
    }
    assert_eq!(dequantize(1, 0, 0), 0);
    for (l, _) in all_levels() {
        for scf in 0..=63 {
            for v in [0, 1, l, 2 * l, 3 * l, 1 << 20, u32::MAX - 1, u32::MAX] {
                let _ = dequantize(v, l, scf);
            }
        }
    }
    let _ = dequantize(u32::MAX, u32::MAX, 0);
    let _ = dequantize(u32::MAX, 1, 0);
}
