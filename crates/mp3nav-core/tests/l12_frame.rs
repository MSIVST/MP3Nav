//! Layer I/II frame parsing and subband samples (SPEC 4.1 CRC, 4.3, 7).
mod common;

use common::BitWriter;
use common::l12gen::{GenFrame, Spec, generate};
use mp3nav_core::header::{Header, Layer, Mode, Version, parse_header};
use mp3nav_core::l12::frame::{Invalid, Parsed, Side, granule, parse};
use mp3nav_core::l12::tables::layer2_table;

const Q26: f64 = 67_108_864.0;

fn spec(version: Version, layer: Layer, mode: Mode, ext: u8, kbps: u32, rate: u32) -> Spec {
    Spec {
        version,
        layer,
        mode,
        mode_ext: ext,
        kbps,
        rate,
        protected: false,
        frames: 10,
        seed: 1,
        min_scf: 0,
    }
}

fn header_of(bytes: &[u8]) -> Header {
    parse_header([bytes[0], bytes[1], bytes[2], bytes[3]]).unwrap()
}

#[test]
fn generator_frames_parse_as_headers() {
    for protected in [false, true] {
        for layer in [Layer::I, Layer::II] {
            let mut s = spec(Version::Mpeg1, layer, Mode::Stereo, 0, 128, 44_100);
            s.protected = protected;
            s.seed = 7;
            for f in generate(&s) {
                let h = header_of(&f.bytes);
                assert_eq!(h.frame_len, f.bytes.len());
                assert_eq!(h.layer, layer);
                assert_eq!(h.protected, protected);
            }
        }
    }
}

/// Every granule of `f` against the generator's expected samples; returns nonzero samples seen.
fn check_frame(f: &GenFrame, protected: bool, what: &str) -> usize {
    let h = header_of(&f.bytes);
    let mut side = Side::default();
    let p = parse(&f.bytes, &h, &mut side).unwrap_or_else(|e| panic!("{what}: {e:?}"));
    assert_eq!(
        p.crc_ok,
        if protected { Some(true) } else { None },
        "{what}"
    );
    let mut nonzero = 0;
    for g in 0..12 {
        let mut out = [[0i32; 32]; 6];
        let n = granule(&f.bytes, &h, &side, &p, g, &mut out);
        assert_eq!(n, if h.layer == Layer::I { 1 } else { 3 });
        for ch in 0..h.channels() {
            for slot in 0..n {
                for sb in 0..32 {
                    let want = f.subbands[g * n + slot][ch][sb] * Q26;
                    let got = out[ch * 3 + slot][sb];
                    assert!(
                        (got as f64 - want).abs() <= 4.0,
                        "{what}: g {g} ch {ch} slot {slot} sb {sb}: {got} vs {want}"
                    );
                    nonzero += (got != 0) as usize;
                }
            }
        }
    }
    nonzero
}

#[test]
fn parse_matches_generator() {
    use Layer::{I, II};
    use Mode::*;
    use Version::*;
    // (name, version, layer, mode, mode extensions, kbit/s, rate)
    let cases: Vec<(&str, Version, Layer, Mode, Vec<u8>, u32, u32)> = vec![
        ("l1_m1_44_stereo", Mpeg1, I, Stereo, vec![0], 384, 44_100),
        (
            "l1_m1_44_joint",
            Mpeg1,
            I,
            JointStereo,
            vec![0, 1, 2, 3],
            256,
            44_100,
        ),
        ("l1_m1_44_dual", Mpeg1, I, DualChannel, vec![0], 320, 44_100),
        ("l1_m1_44_mono", Mpeg1, I, Mono, vec![0], 192, 44_100),
        ("l1_m1_48_stereo", Mpeg1, I, Stereo, vec![0], 448, 48_000),
        ("l1_m1_32_mono", Mpeg1, I, Mono, vec![0], 32, 32_000),
        ("l1_m2_22_stereo", Mpeg2, I, Stereo, vec![0], 256, 22_050),
        ("l1_m2_16_mono", Mpeg2, I, Mono, vec![0], 32, 16_000),
        ("l1_m25_8_stereo", Mpeg25, I, Stereo, vec![0], 64, 8_000),
        ("l2_b2a", Mpeg1, II, Stereo, vec![0], 128, 44_100),
        (
            "l2_b2b_joint",
            Mpeg1,
            II,
            JointStereo,
            vec![0, 1, 2, 3],
            192,
            44_100,
        ),
        ("l2_b2c", Mpeg1, II, Stereo, vec![0], 64, 48_000),
        (
            "l2_b2c_joint_ext3",
            Mpeg1,
            II,
            JointStereo,
            vec![3],
            64,
            48_000,
        ),
        ("l2_b2d", Mpeg1, II, Stereo, vec![0], 96, 32_000),
        ("l2_lsf_24", Mpeg2, II, Stereo, vec![0], 160, 24_000),
        ("l2_lsf_m25_8_mono", Mpeg25, II, Mono, vec![0], 32, 8_000),
        ("l2_dual_44", Mpeg1, II, DualChannel, vec![0], 384, 44_100),
        ("l2_mono_48", Mpeg1, II, Mono, vec![0], 192, 48_000),
    ];
    let mut seed = 0x1234_5678u64;
    for (name, version, layer, mode, exts, kbps, rate) in cases {
        for ext in exts {
            for protected in [false, true] {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let mut s = spec(version, layer, mode, ext, kbps, rate);
                s.protected = protected;
                s.seed = seed;
                let frames = generate(&s);
                assert_eq!(frames.len(), 10);
                let mut nonzero = 0;
                for (i, f) in frames.iter().enumerate() {
                    nonzero += check_frame(f, protected, &format!("{name} ext {ext} frame {i}"));
                }
                assert!(nonzero > 0, "{name}: generator produced only silence");
            }
        }
    }
}

/// A frame made of a generated header and a hand-built body, padded to the header's length.
fn hand_frame(s: &Spec, body: &BitWriter) -> (Vec<u8>, Header) {
    let g = &generate(&Spec { frames: 1, ..*s })[0];
    let h = header_of(&g.bytes);
    let mut bytes = g.bytes[..4].to_vec();
    bytes.extend_from_slice(body.bytes());
    assert!(bytes.len() <= h.frame_len);
    bytes.resize(h.frame_len, 0);
    (bytes, h)
}

fn parse_err(bytes: &[u8], h: &Header) -> Result<Parsed, Invalid> {
    parse(bytes, h, &mut Side::default())
}

#[test]
fn layer1_alloc_15_is_invalid() {
    let s = spec(Version::Mpeg1, Layer::I, Mode::Stereo, 0, 384, 44_100);
    // sb 1, channel 1 is allocation 15; everything else 0.
    let mut w = BitWriter::new();
    for sb in 0..32 {
        for ch in 0..2 {
            w.put(if sb == 1 && ch == 1 { 15 } else { 0 }, 4);
        }
    }
    let (bytes, h) = hand_frame(&s, &w);
    assert_eq!(parse_err(&bytes, &h), Err(Invalid::Layer1Alloc15));
}

/// SPEC 4.3 (ledger R9): scalefactor index 63, which 11172-3's table omits, is not an error: the
/// frame parses and the subband's samples follow the formula, s'' 2^(1 - 63/3) = s'' 2^-20.
#[test]
fn scalefactor_63_decodes() {
    // s'' 2^(1 - i/3) in Q26 for code v of an L-level quantiser.
    let want = |v: u32, l: u32, i: u32| {
        (2.0 * v as f64 - (l as f64 - 1.0)) / l as f64 * 2f64.powf(1.0 - i as f64 / 3.0) * Q26
    };
    let mut side = Side::default();

    // Layer I: sb 0, channel 0 allocation 2 (7 levels, 3-bit samples), scalefactor index 63;
    // the sample of granule g is g % 7.
    let s = spec(Version::Mpeg1, Layer::I, Mode::Stereo, 0, 384, 44_100);
    let mut w = BitWriter::new();
    for sb in 0..32 {
        for ch in 0..2 {
            w.put(if sb == 0 && ch == 0 { 2 } else { 0 }, 4);
        }
    }
    w.put(63, 6);
    for g in 0..12 {
        w.put(g % 7, 3);
    }
    let (bytes, h) = hand_frame(&s, &w);
    let p = parse(&bytes, &h, &mut side).expect("Layer I: index 63 parses");
    for g in 0..12 {
        let mut out = [[0i32; 32]; 6];
        assert_eq!(granule(&bytes, &h, &side, &p, g, &mut out), 1);
        let x = want(g as u32 % 7, 7, 63);
        assert!(
            (out[0][0] as f64 - x).abs() <= 4.0,
            "Layer I g {g}: {} vs {x}",
            out[0][0]
        );
    }

    // Layer II (B.2a): sb 0, channel 0 allocation 4 (row A: 31 levels, 5-bit samples), scfsi 0
    // with indices 63, 5, 63 for parts 0, 1, 2; the sample of slot t is 7 t % 31.
    let s = spec(Version::Mpeg1, Layer::II, Mode::Stereo, 0, 128, 44_100);
    let (_, h) = hand_frame(&s, &BitWriter::new());
    let t = layer2_table(&h);
    assert_eq!(
        t.quant(0, 4).map(|q| (q.levels, q.bits, q.grouped)),
        Some((31, 5, false))
    );
    let mut w = BitWriter::new();
    for sb in 0..t.sblimit {
        for ch in 0..2 {
            w.put(if sb == 0 && ch == 0 { 4 } else { 0 }, t.nbal(sb));
        }
    }
    w.put(0, 2);
    for i in [63, 5, 63] {
        w.put(i, 6);
    }
    for slot in 0..36 {
        w.put(7 * slot % 31, 5);
    }
    let (bytes, h) = hand_frame(&s, &w);
    let p = parse(&bytes, &h, &mut side).expect("Layer II: index 63 parses");
    for g in 0..12 {
        let mut out = [[0i32; 32]; 6];
        assert_eq!(granule(&bytes, &h, &side, &p, g, &mut out), 3);
        for k in 0..3 {
            let slot = 3 * g as u32 + k as u32;
            let x = want(7 * slot % 31, 31, [63, 5, 63][g / 4]);
            assert!(
                (out[k][0] as f64 - x).abs() <= 4.0,
                "Layer II slot {slot}: {} vs {x}",
                out[k][0]
            );
        }
    }
}

#[test]
fn too_few_bits() {
    // Layer I, MPEG-1 44.1 kHz mono 32 kbit/s: 32 bytes, every allocation 14.
    let s = spec(Version::Mpeg1, Layer::I, Mode::Mono, 0, 32, 44_100);
    let mut w = BitWriter::new();
    for _ in 0..32 {
        w.put(14, 4);
    }
    let (bytes, h) = hand_frame(&s, &w);
    assert_eq!(bytes.len(), 32);
    assert_eq!(parse_err(&bytes, &h), Err(Invalid::TooFewBits));

    // Layer II, MPEG-1 48 kHz mono 32 kbit/s: every allocation at its maximum index.
    let s = spec(Version::Mpeg1, Layer::II, Mode::Mono, 0, 32, 48_000);
    let (_, h) = hand_frame(&s, &BitWriter::new());
    let t = layer2_table(&h);
    let mut w = BitWriter::new();
    for sb in 0..t.sblimit {
        w.put((1 << t.nbal(sb)) - 1, t.nbal(sb));
    }
    let (bytes, h) = hand_frame(&s, &w);
    assert_eq!(parse_err(&bytes, &h), Err(Invalid::TooFewBits));
}

#[test]
fn short_or_odd_frames_do_not_panic() {
    let s = spec(Version::Mpeg1, Layer::II, Mode::Stereo, 0, 128, 44_100);
    let f = &generate(&s)[0];
    let h = header_of(&f.bytes);
    for n in [0, 1, 4, 5, 6, 47, 48, 100, f.bytes.len() - 1] {
        let _ = parse_err(&f.bytes[..n], &h);
    }
    let mut long = f.bytes.clone();
    long.extend_from_slice(&[0xFF; 50]);
    assert!(parse_err(&long, &h).is_ok());
}

#[test]
fn crc_mismatch_is_reported() {
    for layer in [Layer::I, Layer::II] {
        let mut s = spec(Version::Mpeg1, layer, Mode::Stereo, 0, 192, 44_100);
        s.protected = true;
        let mut f = generate(&s).remove(0);
        f.bytes[5] ^= 0x01;
        let h = header_of(&f.bytes);
        let p = parse_err(&f.bytes, &h).unwrap();
        assert_eq!(p.crc_ok, Some(false));
    }
}

#[test]
fn unused_codes_decode_bounded() {
    // B.2a stereo. Channel 0 only: sb 0 allocation 2 (7 levels, 3-bit codes), sb 1 allocation 1
    // (3 levels, grouped 5 bits), sb 3 allocation 2 (5 levels, 7 bits), sb 4 allocation 4
    // (9 levels, 10 bits). Scalefactor indices 10, 11, 12, 13 (scfsi 2: one for all parts).
    let s = spec(Version::Mpeg1, Layer::II, Mode::Stereo, 0, 128, 44_100);
    let (_, h) = hand_frame(&s, &BitWriter::new());
    let t = layer2_table(&h);
    let alloc = |sb: usize| match sb {
        0 => 2,
        1 => 1,
        3 => 2,
        4 => 4,
        _ => 0,
    };
    let mut w = BitWriter::new();
    for sb in 0..t.sblimit {
        w.put(alloc(sb), t.nbal(sb));
        w.put(0, t.nbal(sb));
    }
    for _ in 0..4 {
        w.put(2, 2);
    }
    for scf in [10, 11, 12, 13] {
        w.put(scf, 6);
    }
    for g in 0..12 {
        if g == 0 {
            for _ in 0..3 {
                w.put(7, 3); // all ones, 7 levels
            }
            w.put(31, 5); // 3 levels
            w.put(127, 7); // 5 levels
            w.put(1023, 10); // 9 levels
        } else {
            w.put(0, 9 + 5 + 7 + 10);
        }
    }
    let (bytes, h) = hand_frame(&s, &w);
    let mut side = Side::default();
    let p = parse(&bytes, &h, &mut side).unwrap();
    let mut out = [[0i32; 32]; 6];
    assert_eq!(granule(&bytes, &h, &side, &p, 0, &mut out), 3);

    let want = |v: u32, l: u32, scf: u32| {
        let s2 = (2.0 * v as f64 - (l as f64 - 1.0)) / l as f64;
        assert!(s2.abs() < 2.0, "s'' = {s2}");
        s2 * 2f64.powf(1.0 - scf as f64 / 3.0) * Q26
    };
    let check = |sb: usize, slot: usize, v: u32, l: u32, scf: u32| {
        let got = out[slot][sb] as f64;
        assert!(
            (got - want(v, l, scf)).abs() <= 4.0,
            "sb {sb} slot {slot}: {got}"
        );
    };
    for slot in 0..3 {
        check(0, slot, 7, 7, 10);
    }
    // c = 31, L = 3: v = 31 mod 3, (31 div 3) mod 3, 31 div 9 = 1, 1, 3.
    for (slot, v) in [1, 1, 3].into_iter().enumerate() {
        check(1, slot, v, 3, 11);
    }
    // c = 127, L = 5: 2, 0, 5.
    for (slot, v) in [2, 0, 5].into_iter().enumerate() {
        check(3, slot, v, 5, 12);
    }
    // c = 1023, L = 9: 6, 5, 12.
    for (slot, v) in [6, 5, 12].into_iter().enumerate() {
        check(4, slot, v, 9, 13);
    }
}

#[test]
fn layer2_fixtures_parse() {
    let files = common::layer2_valid();
    assert!(!files.is_empty());
    for path in files {
        let data = common::read(&path);
        let frames = common::frame_offsets(&data);
        assert!(!frames.is_empty(), "{path:?}");
        for (i, (at, h)) in frames.iter().enumerate() {
            assert_eq!(h.layer, Layer::II);
            let mut side = Side::default();
            let frame = &data[*at..*at + h.frame_len];
            let p = parse(frame, h, &mut side);
            assert!(p.is_ok(), "{path:?} frame {i}: {p:?}");
        }
    }
}

#[test]
fn random_frames_never_panic() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let (mut ok, mut err) = (0usize, 0usize);
    let total = 20_000;
    for n in 0..total {
        let version = [3u8, 2, 0][(next() % 3) as usize];
        let layer = 2 + (next() % 2) as u8; // 3 = I, 2 = II
        let b1 = 0xE0 | version << 3 | layer << 1 | (next() & 1) as u8;
        let b2 =
            ((1 + next() % 14) as u8) << 4 | ((next() % 3) as u8) << 2 | ((next() & 1) as u8) << 1;
        let b3 = ((next() & 0xFF) as u8) & 0xF0;
        let h = parse_header([0xFF, b1, b2, b3]).expect("valid header");
        let mut frame: Vec<u8> = (0..h.frame_len).map(|_| next() as u8).collect();
        if n % 2 == 1 {
            // Sparse payload: mostly small allocations, so the frame can pass; the random-byte
            // frames above mostly end in an Invalid.
            for b in frame.iter_mut() {
                *b &= (next() as u8) & (next() as u8) & (next() as u8);
            }
        }
        frame[..4].copy_from_slice(&[0xFF, b1, b2, b3]);
        if n % 7 == 0 {
            frame.truncate((next() as usize) % (frame.len() + 1));
        }
        let mut side = Side::default();
        match parse(&frame, &h, &mut side) {
            Ok(p) => {
                ok += 1;
                for g in 0..13 {
                    let mut out = [[0i32; 32]; 6];
                    let c = granule(&frame, &h, &side, &p, g, &mut out);
                    assert_eq!(
                        c,
                        if g > 11 {
                            0
                        } else if h.layer == Layer::I {
                            1
                        } else {
                            3
                        }
                    );
                }
                let mut small = [[0i32; 32]; 1];
                if h.channels() == 2 {
                    assert_eq!(granule(&frame, &h, &side, &p, 0, &mut small), 0);
                }
            }
            Err(_) => err += 1,
        }
    }
    println!("ok {ok}, err {err}");
    assert!(ok * 100 >= total, "Ok frames: {ok}");
    assert!(err * 100 >= total, "Err frames: {err}");
}
