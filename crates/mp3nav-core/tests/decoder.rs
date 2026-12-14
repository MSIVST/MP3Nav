//! Frame decoder (SPEC 6, 7): frame API results, state, starvation and damaged input, for
//! Layer III and Layers I and II.
mod common;
use common::l12gen::{Spec, gen_l12_streams, generate, stream};
use common::*;
use mp3nav_core::decoder::{DecodeError, Decoder, FrameInfo};
use mp3nav_core::header::{Header, Layer, Mode, Version, find_frame, parse_header};
use mp3nav_core::l12::frame::{Invalid, Side, parse};
use mp3nav_core::l12::tables::layer2_table;

const TONE: &str = "m1_cbr128_stereo_tone.mp3";

fn fixture(name: &str) -> Vec<u8> {
    read(fixtures().join("valid").join(name))
}

fn boxed() -> Box<Decoder> {
    Box::new(Decoder::new())
}

fn samples_per_channel(h: &Header) -> usize {
    if h.version == Version::Mpeg1 {
        1152
    } else {
        576
    }
}

/// Frames whose main_data_begin reaches further back than the main data held since `from`
/// (at most 511 bytes are kept): the frames a decoder started at `from` must drop (SPEC 6).
fn starved_from(data: &[u8], offs: &[(usize, Header)], from: usize) -> Vec<usize> {
    let mut held = 0usize;
    let mut starved = Vec::new();
    for (i, (at, h)) in offs.iter().enumerate().skip(from) {
        let side = at + 4 + if h.protected { 2 } else { 0 };
        let mdb = if h.is_lsf() {
            data[side] as usize
        } else {
            (data[side] as usize) << 1 | (data[side + 1] >> 7) as usize
        };
        if mdb > held {
            starved.push(i);
        }
        held = (held + h.frame_len - (side - at) - h.side_info_len()).min(511);
    }
    starved
}

/// Interleaved PCM of each frame of a clean decode from the start (every frame `Ok`).
fn frame_pcm(data: &[u8]) -> Vec<Vec<i16>> {
    let mut dec = boxed();
    let mut pcm = [0i16; 2 * 1152];
    frame_offsets(data)
        .iter()
        .map(|&(at, h)| {
            let d = dec.decode_frame(&data[at..], &mut pcm);
            let (n, info) = d.result.expect("clean decode");
            assert_eq!(d.used, h.frame_len);
            pcm[..n * info.channels as usize].to_vec()
        })
        .collect()
}

#[test]
fn size_within_budget() {
    let size = size_of::<Decoder>();
    println!("size_of::<Decoder>() = {size}");
    assert!(size <= 24_576, "{size}");
}

#[test]
fn zeroed_equals_new() {
    let data = fixture(TONE);
    // SAFETY: an all-zero Decoder is a valid, freshly reset decoder (SPEC 3).
    let mut zeroed: Box<Decoder> = unsafe { Box::<Decoder>::new_zeroed().assume_init() };
    let a = decode_run(&mut zeroed, &data);
    let b = decode_run(&mut boxed(), &data);
    assert!(a.pcm.len() > 50 * 2304);
    assert!(a.pcm == b.pcm, "zeroed and new decoders differ");
    assert_eq!(a.frames, b.frames);
}

#[test]
fn decodes_every_layer3_fixture() {
    for path in layer3_valid() {
        let data = read(&path);
        let offs = frame_offsets(&data);
        let run = decode_run(&mut boxed(), &data);
        let name = path.file_name().unwrap().to_string_lossy();
        assert_eq!(run.frames.len(), offs.len(), "{name}: one result per frame");
        for (i, ((pos, r), (at, h))) in run.frames.iter().zip(&offs).enumerate() {
            assert!(*pos <= *at, "{name} frame {i}");
            match r {
                Ok((n, info)) => {
                    assert_eq!(*n, samples_per_channel(h), "{name} frame {i}");
                    assert!(*n == 1152 || *n == 576);
                    let want = FrameInfo {
                        channels: h.channels() as u8,
                        sample_rate: h.sample_rate,
                        bitrate: h.bitrate,
                        layer: 3,
                        version: match h.version {
                            Version::Mpeg1 => 0,
                            Version::Mpeg2 => 1,
                            Version::Mpeg25 => 2,
                        },
                        crc_ok: h.protected.then_some(true),
                    };
                    assert_eq!(*info, want, "{name} frame {i}");
                }
                Err(e) => assert!(i < 2 && *e == DecodeError::Bad, "{name} frame {i}: {e:?}"),
            }
        }
        println!("{name}: {} frames, {} samples", offs.len(), run.pcm.len());
    }
}

/// Decoding from `from` (fresh or reset decoder): exactly the starved frames are `Bad`, every
/// other frame is `Ok`, and once the filter state has been refilled the PCM equals the clean
/// decode's, so no starved frame produced garbage. The first decoded granule starts from a stale
/// overlap, and the synthesis window (16 slots) carries its subband samples into the next one,
/// so the output is exact from the third decoded granule on.
fn check_recovery(name: &str, data: &[u8], dec: &mut Decoder, from: usize) -> usize {
    let offs = frame_offsets(data);
    let clean = frame_pcm(data);
    let starved = starved_from(data, &offs, from);
    let mut pcm = [0i16; 2 * 1152];
    let mut granules = 0;
    for (i, &(at, h)) in offs.iter().enumerate().skip(from) {
        let d = dec.decode_frame(&data[at..], &mut pcm);
        assert_eq!(d.used, h.frame_len, "{name} frame {i}");
        match d.result {
            Err(e) => {
                assert_eq!(e, DecodeError::Bad, "{name} frame {i}");
                assert!(
                    starved.contains(&i),
                    "{name} frame {i}: Bad but not starved"
                );
            }
            Ok((n, info)) => {
                assert!(!starved.contains(&i), "{name} frame {i}: starved but Ok");
                if granules >= 2 {
                    let got = &pcm[..n * info.channels as usize];
                    assert!(
                        got == &clean[i][..],
                        "{name} frame {i}: PCM differs from clean"
                    );
                }
                granules += n / 576;
            }
        }
    }
    starved.len()
}

/// Header damage of SPEC 7 "Other junk between frames" (ledger R31, R35).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Damage {
    /// Layer bits set to Layer II or I: the frame is read as that layer, decoded or dropped, and
    /// its main data never enters the reservoir.
    LayerII,
    LayerI,
    /// First header byte zeroed: the frame's bytes are skipped as junk.
    SyncByte,
    /// Bitrate index lowered by one: the frame decodes with a valid but wrong (shorter) length,
    /// and the next call skips the rest of the real frame as junk.
    ShorterFrame,
}

/// Damages frame `k` of `clean` and decodes the whole stream call by call, advancing by `used`.
/// The reservoir must be dropped by the time the first clean frame after the damage (j0) is
/// decoded, so from j0 on exactly the frames the starvation model counted from j0 predicts are
/// `Bad`, every other frame is `Ok`, and the PCM equals the clean decode's from the third decoded
/// granule (as in `check_recovery`): no frame decodes misaligned main data. The damaged frame
/// itself may be `Ok` or `Bad`: read as Layer I or II, its fields may pass that layer's checks
/// (SPEC 7: a Layer I/II decode of Layer III bytes cannot be told apart), and with a shorter
/// length it may decode (undetectable). Returns the number of `Bad` frames from j0 on.
fn check_damage(name: &str, clean: &[u8], k: usize, damage: Damage) -> usize {
    let offs = frame_offsets(clean);
    let want = frame_pcm(clean);
    let (at, h) = offs[k];
    let mut data = clean.to_vec();
    match damage {
        Damage::LayerII => data[at + 1] = data[at + 1] & !0x06 | 0x04,
        Damage::LayerI => data[at + 1] |= 0x06,
        Damage::SyncByte => data[at] = 0,
        Damage::ShorterFrame => {
            data[at + 2] -= 0x10;
            let short = parse_header(data[at..at + 4].try_into().unwrap())
                .unwrap()
                .frame_len;
            assert!(short < h.frame_len, "{name} frame {k}");
            // A gap of zero bytes keeps the reservoir (SPEC 7), so the rest must not be all zero.
            assert!(
                data[at + short..at + h.frame_len].iter().any(|&b| b != 0),
                "{name} frame {k}"
            );
        }
    }
    let mut dec = boxed();
    let mut pcm = [0i16; 2 * 1152];
    let (mut pos, mut granules, mut bad, mut ok) = (0, 0, 0, 0);
    let mut model: Option<(usize, Vec<usize>)> = None;
    while let Some((off, _)) = find_frame(&data[pos..]) {
        let d = dec.decode_frame(&data[pos..], &mut pcm);
        if d.result == Err(DecodeError::Truncated) {
            break;
        }
        let found = pos + off;
        pos += d.used;
        if found < at {
            continue;
        }
        if found == at {
            assert_ne!(damage, Damage::SyncByte, "{name}");
            let r = d.result;
            assert!(
                matches!(r, Ok(_) | Err(DecodeError::Bad)),
                "{name} {damage:?}: damaged {r:?}"
            );
            continue;
        }
        let j = offs.iter().position(|&(o, _)| o == found);
        let j =
            j.unwrap_or_else(|| panic!("{name} {damage:?}: a frame at {found}, not a clean one"));
        let (j0, starved) = model.get_or_insert_with(|| (j, starved_from(clean, &offs, j)));
        let what =
            format!("{name} {damage:?} at frame {k}: frame {j} (first after the damage {j0})");
        match d.result {
            Err(e) => {
                assert_eq!(e, DecodeError::Bad, "{what}");
                assert!(starved.contains(&j), "{what}: Bad but not starved");
                bad += 1;
            }
            Ok((n, info)) => {
                assert!(
                    !starved.contains(&j),
                    "{what}: starved but Ok (misaligned main data)"
                );
                if granules >= 2 {
                    let got = &pcm[..n * info.channels as usize];
                    assert!(got == &want[j][..], "{what}: PCM differs from clean");
                    ok += 1;
                }
                granules += n / 576;
            }
        }
    }
    // The damage must matter (some frames after it reference the lost main data), and the
    // stream must recover.
    assert!(
        bad > 0 && ok >= 10,
        "{name} {damage:?} at frame {k}: {bad} Bad, {ok} exact"
    );
    bad
}

/// SPEC 7 "Other junk between frames": a damaged header (Layer I/II bits, a broken sync byte, a
/// bitrate index giving a shorter frame) drops the reservoir, so the frames that reference the
/// lost main data are `Bad`, never misaligned `Ok` audio, and the output is exact again after
/// recovery (ledger R31, R35).
#[test]
fn damaged_header_drops_the_reservoir() {
    let damages = [
        Damage::LayerII,
        Damage::LayerI,
        Damage::SyncByte,
        Damage::ShorterFrame,
    ];
    for name in ["m1_vbr2_joint_noise.mp3", "m1_vbr5_mono_clicks.mp3", TONE] {
        let clean = fixture(name);
        let offs = frame_offsets(&clean);
        for damage in damages {
            // From frame 20 on; a shorter frame needs a bitrate index above 1.
            let k = (20..offs.len())
                .find(|&k| damage != Damage::ShorterFrame || clean[offs[k].0 + 2] >> 4 > 1)
                .unwrap();
            let bad = check_damage(name, &clean, k, damage);
            println!("{name}: {damage:?} at frame {k}: {bad} Bad after it");
        }
    }
}

/// SPEC 7: a call that skips non-zero junk drops the reservoir also when it returns `Truncated`
/// (no sync in the input, or junk before a frame that does not fit); zero bytes keep it. The
/// junk comes between frames k - 1 and k; then frames k.. are decoded.
#[test]
fn truncated_call_over_junk_drops_the_reservoir() {
    let clean = fixture(TONE);
    let offs = frame_offsets(&clean);
    let want = frame_pcm(&clean);
    let k = 20;
    let (at, h) = offs[k];
    let mut pcm = [0i16; 2 * 1152];
    for fill in [0x55u8, 0] {
        // No sync: all but the last 3 bytes are skipped.
        let no_sync = vec![fill; 64];
        // Junk, then frame k cut short.
        let mut partial = vec![fill; 40];
        partial.extend_from_slice(&clean[at..at + h.frame_len / 2]);
        for (junk, used) in [(&no_sync, 61), (&partial, 40)] {
            let mut dec = boxed();
            for &(o, _) in &offs[..k] {
                dec.decode_frame(&clean[o..], &mut pcm);
            }
            let d = dec.decode_frame(junk, &mut pcm);
            assert_eq!(
                (d.used, d.result),
                (used, Err(DecodeError::Truncated)),
                "fill {fill:#x}"
            );
            if fill != 0 {
                let bad = check_recovery(TONE, &clean, &mut dec, k);
                assert!(
                    bad > 0,
                    "fill {fill:#x}, used {used}: the reservoir was kept"
                );
            } else {
                // Zero bytes: the reservoir and the filter state carry on, every frame is exact.
                for (i, &(o, _)) in offs.iter().enumerate().skip(k) {
                    let (n, _) = dec
                        .decode_frame(&clean[o..], &mut pcm)
                        .result
                        .expect("zero gap");
                    assert!(
                        pcm[..2 * n] == want[i][..],
                        "zero gap, used {used}: frame {i}"
                    );
                }
            }
        }
    }
}

#[test]
fn starts_mid_stream_recovers() {
    for path in layer3_valid() {
        let data = read(&path);
        let name = path.file_name().unwrap().to_string_lossy();
        let offs = frame_offsets(&data);
        // Start at the 4th frame's offset.
        let bad = check_recovery(&name, &data, &mut boxed(), 3);
        // Decode the first 10 frames, reset, and go on.
        let mut dec = boxed();
        let mut pcm = [0i16; 2 * 1152];
        for &(at, _) in &offs[..10] {
            dec.decode_frame(&data[at..], &mut pcm)
                .result
                .expect("clean frame");
        }
        dec.reset();
        let bad_reset = check_recovery(&name, &data, &mut dec, 10);
        println!("{name}: {bad} Bad after a start at frame 3, {bad_reset} after a reset at 10");
        if *name == *TONE {
            assert!(bad <= 2 && bad_reset <= 2, "{name}: {bad}, {bad_reset}");
        }
    }
}

/// Energy of the DFT bins k0..=N/2 of `x` (N = x.len()), the one-sided spectrum numpy's `rfft`
/// gives.
fn bins_energy(x: &[f64], k0: usize) -> f64 {
    let n = x.len();
    let tab: Vec<(f64, f64)> = (0..n)
        .map(|i| (std::f64::consts::TAU * i as f64 / n as f64).sin_cos())
        .collect();
    (k0..=n / 2)
        .map(|k| {
            let (mut re, mut im, mut idx) = (0.0, 0.0, 0);
            for &v in x {
                let (s, c) = tab[idx];
                re += v * c;
                im += v * s;
                idx += k;
                if idx >= n {
                    idx -= n;
                }
            }
            re * re + im * im
        })
        .sum()
}

/// SPEC 4.2 top-band rule (R10, R10a), LSF intensity stereo (the right channel's scalefactors,
/// read through `read_lsf`'s intensity variant) and mixed blocks, end to end through `Decoder`:
/// MP3Nav's `is_topband` fixtures code the band below the top band (long 21, short 12) with
/// intensity stereo, legal, illegal or below the bound; the top band must follow it. Each file
/// decodes in full, and the right/left energy of the decoded PCM above the top band's first line
/// lies in the manifest's `r_over_l_energy` range (0 when the top band is plain stereo with an
/// empty right channel or MPEG-1 position 6; 2^-7 for LSF position 14 with intensity_scale 1).
#[test]
fn intensity_top_band_end_to_end() {
    let dir = fixtures().join("is_topband");
    let manifest = String::from_utf8(read(dir.join("manifest.json"))).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("is_topband readable")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter_map(|n| n.strip_suffix(".mp3").map(String::from))
        .collect();
    names.sort();
    assert_eq!(names.len(), 11, "{names:?}");
    assert_eq!(manifest.matches("\"r_over_l_energy\"").count(), names.len());
    for name in &names {
        let at = manifest
            .find(&format!("\"{name}\": {{"))
            .unwrap_or_else(|| panic!("{name}"));
        let obj = &manifest[at..at + manifest[at..].find('}').unwrap()];
        let run = decode_run(&mut boxed(), &read(dir.join(format!("{name}.mp3"))));
        let frames: usize = manifest_field(obj, "frames").parse().unwrap();
        let ok = run
            .frames
            .iter()
            .filter(|(_, r)| r.as_ref().is_ok_and(|(_, i)| i.channels == 2));
        assert_eq!((ok.count(), run.frames.len()), (frames, frames), "{name}");
        // First line of the top band: long band 21, short band 12 (ISO/IEC 11172-3 Table B.8,
        // 13818-3 Table B.2); for a mixed block the short one. Line l of 576 (192 per window)
        // is at l / 1152 (l / 384) of the sample rate, so it is DFT bin l N / 1152 (l N / 384).
        let short = manifest_field(obj, "block") != "\"long\"";
        let line = match (manifest_field(obj, "layer3"), short) {
            ("\"mpeg1 44.1 kHz\"", false) => 418,
            ("\"mpeg1 44.1 kHz\"", true) => 136,
            ("\"lsf 22.05 kHz\"", false) => 522,
            ("\"lsf 22.05 kHz\"", true) => 174,
            (other, _) => panic!("{name}: {other}"),
        };
        let (l, r): (Vec<f64>, Vec<f64>) = run
            .pcm
            .chunks(2)
            .map(|s| (s[0] as f64, s[1] as f64))
            .unzip();
        let k0 = (line * l.len()).div_ceil(if short { 384 } else { 1152 });
        let (el, er) = (bins_energy(&l, k0), bins_energy(&r, k0));
        let range = manifest_field(obj, "r_over_l_energy");
        let (lo, hi) = range.trim_matches(['[', ']']).split_once(',').unwrap();
        let (lo, hi): (f64, f64) = (lo.trim().parse().unwrap(), hi.trim().parse().unwrap());
        // The left channel carries the top band's signal (Parseval: the one-sided bins hold
        // half of N times the energy).
        let share = 2.0 * el / (l.len() as f64 * l.iter().map(|v| v * v).sum::<f64>());
        println!(
            "{name}: top band R/L {:.5} in [{lo}, {hi}], {share:.3} of L's energy",
            er / el
        );
        assert!(
            share > 0.5,
            "{name}: the top band holds {share:.3} of the left channel"
        );
        assert!(
            (lo..=hi).contains(&(er / el)),
            "{name}: R/L {} not in [{lo}, {hi}]",
            er / el
        );
    }
}

/// Ruling R26: a protected frame whose CRC fails is still decoded and returned `Ok`, with
/// `crc_ok = Some(false)`; the caller decides.
#[test]
fn crc_failure_is_reported_not_dropped() {
    let clean = fixture("m1_cbr128_crc_tone.mp3");
    let offs = frame_offsets(&clean);
    let (at, h) = offs[5];
    assert!(h.protected);
    let mut data = clean.clone();
    data[at + 4] ^= 0x01; // the stored CRC word
    let want = frame_pcm(&clean);
    let mut dec = boxed();
    let mut pcm = [0i16; 2 * 1152];
    for (i, &(at, _)) in offs.iter().enumerate() {
        let (n, info) = dec
            .decode_frame(&data[at..], &mut pcm)
            .result
            .expect("decoded");
        assert_eq!(info.crc_ok, Some(i != 5), "frame {i}");
        assert!(pcm[..2 * n] == want[i][..], "frame {i}");
    }
}

/// A stereo frame after mono frames starts channel 1 from silence: no overlap or synthesis
/// history is left from the last stereo frame before the mono ones. Decoder `a` decodes stereo
/// frames, then mono frames, then a stereo stream from its start; `b` (fresh) only the last two.
/// In `a` the first mono frame continues channel 0 from the stereo left channel; from the second
/// mono frame (third granule) on, channel 0's state is the mono frames' in both, so their PCM
/// must be equal.
#[test]
fn stereo_after_mono_starts_channel_1_clean() {
    let stereo = fixture(TONE);
    let mono = fixture("m1_vbr5_mono_clicks.mp3");
    let (s_offs, m_offs) = (frame_offsets(&stereo), frame_offsets(&mono));
    let mut pcm = [0i16; 2 * 1152];
    let mut a = boxed();
    for &(o, _) in &s_offs[..20] {
        a.decode_frame(&stereo[o..], &mut pcm)
            .result
            .expect("stereo frame");
    }
    let mut b = boxed();
    let mut run = |dec: &mut Decoder| {
        let mut out = Vec::new();
        for (data, offs) in [(&mono, &m_offs[..4]), (&stereo, &s_offs[..8])] {
            for &(o, _) in offs {
                let (n, info) = dec
                    .decode_frame(&data[o..], &mut pcm)
                    .result
                    .expect("frame");
                out.push(pcm[..n * info.channels as usize].to_vec());
            }
        }
        out
    };
    let (pa, pb) = (run(&mut a), run(&mut b));
    for (i, (x, y)) in pa.iter().zip(&pb).enumerate().skip(1) {
        assert!(
            x == y,
            "frame {i} after the switch to mono: PCM differs from a fresh decoder's"
        );
    }
}

fn version_code(v: Version) -> u8 {
    match v {
        Version::Mpeg1 => 0,
        Version::Mpeg2 => 1,
        Version::Mpeg25 => 2,
    }
}

fn header_of(bytes: &[u8]) -> Header {
    parse_header(bytes[..4].try_into().unwrap()).unwrap()
}

/// A generated stream of `frames` frames, unprotected, `min_scf` 12.
fn gen_spec(layer: Layer, mode: Mode, kbps: u32, frames: usize, seed: u64) -> Spec {
    Spec {
        version: Version::Mpeg1,
        layer,
        mode,
        mode_ext: 0,
        kbps,
        rate: 44_100,
        protected: false,
        frames,
        seed,
        min_scf: 12,
    }
}

/// SPEC 4.3, 6: every frame of the Layer II valid fixtures decodes, and the totals equal MP3Nav's
/// (`valid/manifest.json`, `expected.host-fpm-default`).
#[test]
fn layer2_fixtures_decode() {
    let want = [
        ("l2_m1_192_stereo_sweep.mp3", 58, 66_816, 2, 44_100),
        ("l2_m1_384_stereo_clicks.mp3", 58, 66_816, 2, 44_100),
        ("l2_m1_64_48k_mono_noise.mp3", 63, 72_576, 1, 48_000),
        ("l2_m2_64_22k_stereo_sweep.mp3", 29, 33_408, 2, 22_050),
    ];
    let names: Vec<_> = layer2_valid()
        .iter()
        .map(|p| p.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        want.map(|w| w.0).to_vec(),
        "the Layer II valid fixtures"
    );
    for (name, frames, samples, channels, rate) in want {
        let run = decode_run(&mut boxed(), &fixture(name));
        assert_eq!(run.frames.len(), frames, "{name}");
        for (pos, r) in &run.frames {
            let (n, info) = r.unwrap_or_else(|e| panic!("{name} at {pos}: {e:?}"));
            assert_eq!(
                (n, info.channels, info.sample_rate),
                (1152, channels, rate),
                "{name}"
            );
            assert_eq!((info.layer, info.crc_ok), (2, None), "{name} at {pos}");
        }
        assert_eq!(run.pcm.len(), samples * channels as usize, "{name}");
        println!("{name}: {frames} frames, {samples} samples per channel");
    }
}

/// Every `gen_l12` stream decodes every frame, with the frame description its spec gives and a
/// passing CRC exactly when protected.
#[test]
fn generated_streams_decode() {
    for (name, spec) in gen_l12_streams() {
        let run = decode_run(&mut boxed(), &stream(&generate(&spec)));
        assert_eq!(run.frames.len(), spec.frames, "{name}");
        let channels = if spec.mode == Mode::Mono { 1 } else { 2 };
        let want = FrameInfo {
            channels,
            sample_rate: spec.rate,
            bitrate: spec.kbps * 1000,
            layer: if spec.layer == Layer::I { 1 } else { 2 },
            version: version_code(spec.version),
            crc_ok: spec.protected.then_some(true),
        };
        let samples = if spec.layer == Layer::I { 384 } else { 1152 };
        for (pos, r) in &run.frames {
            assert_eq!(*r, Ok((samples, want)), "{name} at {pos}");
        }
        assert!(run.pcm.iter().any(|&s| s != 0), "{name}: silent");
    }
}

/// SPEC 4.3: MPEG-2.5 Layer I and II frames decode as MPEG-2's. An MPEG-2 16 kHz stream and its
/// copy with MPEG-2.5 version bits (sample-rate index 2 is then 8 kHz; each frame zero-padded to
/// its longer length) give identical PCM. The CRC covers header bytes 2-3 only, not the version.
#[test]
fn mpeg25_equals_mpeg2() {
    for layer in [Layer::I, Layer::II] {
        let spec = Spec {
            version: Version::Mpeg2,
            rate: 16_000,
            protected: true,
            ..gen_spec(layer, Mode::Stereo, 64, 12, 25)
        };
        let frames = generate(&spec);
        let mut m25 = Vec::new();
        for f in &frames {
            let mut b = f.bytes.clone();
            b[1] &= !0x18;
            let h = header_of(&b);
            assert_eq!(
                (h.version, h.sample_rate),
                (Version::Mpeg25, 8000),
                "{layer:?}"
            );
            assert!(h.frame_len > b.len(), "{layer:?}");
            b.resize(h.frame_len, 0);
            m25.extend_from_slice(&b);
        }
        let (a, b) = (
            decode_run(&mut boxed(), &stream(&frames)),
            decode_run(&mut boxed(), &m25),
        );
        assert_eq!((a.frames.len(), b.frames.len()), (12, 12), "{layer:?}");
        for (i, ((_, x), (_, y))) in a.frames.iter().zip(&b.frames).enumerate() {
            let ((nx, ix), (ny, iy)) = (x.unwrap(), y.unwrap());
            assert_eq!(nx, ny, "{layer:?} frame {i}");
            assert_eq!(
                (ix.version, ix.sample_rate, ix.crc_ok),
                (1, 16_000, Some(true))
            );
            assert_eq!(
                (iy.version, iy.sample_rate, iy.crc_ok),
                (2, 8000, Some(true))
            );
        }
        assert!(a.pcm.iter().any(|&s| s != 0), "{layer:?}: silent");
        assert!(
            a.pcm == b.pcm,
            "{layer:?}: MPEG-2.5 PCM differs from MPEG-2"
        );
    }
}

/// SPEC 7: a Layer I/II frame that breaks a rule (Layer II fields that need more bits than the
/// frame holds, a Layer I allocation of 15) is `Bad` before any filter state changes: the other
/// frames decode exactly as in the stream without it.
#[test]
fn layer12_bad_frame_leaves_state() {
    for layer in [Layer::II, Layer::I] {
        let frames = generate(&gen_spec(layer, Mode::Stereo, 192, 12, 7));
        let mut bytes: Vec<Vec<u8>> = frames.iter().map(|f| f.bytes.clone()).collect();
        let f7 = &mut bytes[7];
        let h = header_of(f7);
        let want = if layer == Layer::II {
            // Every allocation field (stereo, no bound: nbal bits per subband and channel, right
            // after the header) at its maximum index: the samples need more bits than the frame.
            let t = layer2_table(&h);
            let bits = 2 * (0..t.sblimit).map(|sb| t.nbal(sb) as usize).sum::<usize>();
            for p in 32..32 + bits {
                f7[p / 8] |= 0x80 >> (p % 8);
            }
            Invalid::TooFewBits
        } else {
            // The first allocation field: channel 0, subband 0, right after the header.
            f7[4] |= 0xF0;
            Invalid::Layer1Alloc15
        };
        assert_eq!(parse(f7, &h, &mut Side::default()), Err(want), "{layer:?}");
        let damaged = decode_run(&mut boxed(), &bytes.concat());
        bytes.remove(7);
        let without = decode_run(&mut boxed(), &bytes.concat());
        assert_eq!(damaged.frames.len(), 12, "{layer:?}");
        assert_eq!(
            damaged.frames[8].0 - damaged.frames[7].0,
            h.frame_len,
            "{layer:?}: used"
        );
        assert!(
            without.frames.iter().all(|f| f.1.is_ok()),
            "{layer:?}: {:?}",
            without.frames
        );
        let mut results: Vec<_> = damaged.frames.iter().map(|f| f.1).collect();
        assert_eq!(results.remove(7), Err(DecodeError::Bad), "{layer:?}");
        assert_eq!(
            results,
            without.frames.iter().map(|f| f.1).collect::<Vec<_>>(),
            "{layer:?}"
        );
        assert!(
            damaged.pcm == without.pcm,
            "{layer:?}: the Bad frame changed the filter state"
        );
    }
}

/// SPEC 6, 7: `SmallBuffer` for a Layer I frame leaves the filter state as it was.
#[test]
fn layer12_small_buffer() {
    let data = stream(&generate(&gen_spec(Layer::I, Mode::Stereo, 384, 2, 3)));
    let h = header_of(&data);
    let mut dec = boxed();
    let mut pcm = vec![0i16; 2 * 384];
    let d = dec.decode_frame(&data, &mut pcm[..2 * 384 - 1]);
    assert_eq!(
        (d.used, d.result.map(|r| r.0)),
        (h.frame_len, Err(DecodeError::SmallBuffer))
    );
    let (n, _) = dec
        .decode_frame(&data, &mut pcm)
        .result
        .expect("full buffer");
    let mut fresh = vec![0i16; 2 * 384];
    boxed()
        .decode_frame(&data, &mut fresh)
        .result
        .expect("fresh decoder");
    assert_eq!(n, 384);
    assert!(pcm.iter().any(|&s| s != 0));
    assert!(pcm == fresh, "SmallBuffer changed the filter state");
}

/// SPEC 6: a Layer I or II stream cut one byte short ends with `Truncated` at its last frame.
#[test]
fn layer12_truncated_last_frame() {
    let generated = stream(&generate(&gen_spec(Layer::I, Mode::Stereo, 384, 10, 5)));
    let l2 = "l2_m1_192_stereo_sweep.mp3";
    for (name, data) in [("generated Layer I", generated), (l2, fixture(l2))] {
        let offs = frame_offsets(&data);
        let (last, h) = *offs.last().unwrap();
        assert_eq!(
            last + h.frame_len,
            data.len(),
            "{name}: the last frame ends the file"
        );
        let cut = &data[..data.len() - 1];
        let mut dec = boxed();
        let mut pcm = [0i16; 2 * 1152];
        let (mut pos, mut ok) = (0, 0);
        loop {
            let d = dec.decode_frame(&cut[pos..], &mut pcm);
            if d.result == Err(DecodeError::Truncated) {
                assert_eq!(
                    pos + d.used,
                    last,
                    "{name}: used = the bytes before the last frame"
                );
                break;
            }
            assert!(d.result.is_ok(), "{name} at {pos}: {:?}", d.result);
            (pos, ok) = (pos + d.used, ok + 1);
        }
        assert_eq!(ok, offs.len() - 1, "{name}");
    }
}

/// A stereo Layer II frame after mono ones starts channel 1 from silence. Decoder `a` decodes 5
/// stereo frames (filling channel 1's synthesis history), 5 mono frames, then 5 stereo frames;
/// `b` (fresh) only the last 5. Their channel-1 PCM must be equal. The leading stereo frames give
/// the reset some state to clear: after mono frames alone, channel 1 is silent anyway (ruling R10).
#[test]
fn layer12_stereo_after_mono_starts_channel_1_clean() {
    let frames = |mode, seed| generate(&gen_spec(Layer::II, mode, 192, 5, seed));
    let (before, mono) = (frames(Mode::Stereo, 1), frames(Mode::Mono, 2));
    let stereo = frames(Mode::Stereo, 3);
    let mut pcm = [0i16; 2 * 1152];
    let mut a = boxed();
    for f in before.iter().chain(&mono) {
        a.decode_frame(&f.bytes, &mut pcm)
            .result
            .expect("frame before the switch");
    }
    let mut b = boxed();
    let mut fresh = [0i16; 2 * 1152];
    for (i, f) in stereo.iter().enumerate() {
        let (n, _) = a
            .decode_frame(&f.bytes, &mut pcm)
            .result
            .expect("stereo frame");
        b.decode_frame(&f.bytes, &mut fresh)
            .result
            .expect("stereo frame");
        let right = |p: &[i16]| {
            p[..2 * n]
                .iter()
                .skip(1)
                .step_by(2)
                .copied()
                .collect::<Vec<_>>()
        };
        assert!(right(&fresh).iter().any(|&s| s != 0));
        assert!(
            right(&pcm) == right(&fresh),
            "stereo frame {i}: channel 1 not from silence"
        );
    }
}

/// SPEC 7: a Layer II frame between Layer III frames drops the reservoir and clears the overlap,
/// and its 36 slots overwrite the 16-slot synthesis history, so the Layer III frames after it
/// decode as in a fresh decoder that starts at the Layer II frame: decoder `a` decodes frames
/// 0-20, the Layer II frame and frames 21-58; `b` the Layer II frame and frames 21-58.
#[test]
fn layer_switch_resets_layer3_state() {
    let data = fixture(TONE);
    let offs = frame_offsets(&data);
    let l2 = &generate(&gen_spec(Layer::II, Mode::Stereo, 128, 1, 11))[0].bytes;
    let starved = starved_from(&data, &offs, 21);
    let (mut pa, mut pb) = ([0i16; 2 * 1152], [0i16; 2 * 1152]);
    let mut a = boxed();
    for &(o, _) in &offs[..21] {
        a.decode_frame(&data[o..], &mut pa)
            .result
            .expect("clean frame");
    }
    let mut b = boxed();
    for dec in [&mut a, &mut b] {
        let (n, info) = dec
            .decode_frame(l2, &mut pa)
            .result
            .expect("Layer II frame");
        assert_eq!((n, info.layer), (1152, 2));
    }
    for (i, &(o, _)) in offs.iter().enumerate().skip(21) {
        let (da, db) = (
            a.decode_frame(&data[o..], &mut pa),
            b.decode_frame(&data[o..], &mut pb),
        );
        assert_eq!(da, db, "frame {i}");
        assert_eq!(
            da.result.is_err(),
            starved.contains(&i),
            "frame {i}: {:?}",
            da.result
        );
        if let Ok((n, info)) = da.result {
            let k = n * info.channels as usize;
            assert!(
                pa[..k] == pb[..k],
                "frame {i}: PCM differs from the fresh decoder's"
            );
        }
    }
    println!("starved from frame 21: {starved:?}");
}

#[test]
fn small_buffer() {
    for (name, need) in [(TONE, 2 * 1152), ("m2_cbr64_22k_mono_sweep.mp3", 576)] {
        let data = fixture(name);
        let offs = frame_offsets(&data);
        let mut dec = boxed();
        let mut pcm = vec![0i16; need];
        let d = dec.decode_frame(&data, &mut pcm[..need - 1]);
        assert_eq!(d.result, Err(DecodeError::SmallBuffer), "{name}");
        assert_eq!(d.used, offs[0].0 + offs[0].1.frame_len, "{name}");
        let d = dec.decode_frame(&data[d.used..], &mut pcm);
        assert_eq!(
            d.result.map(|(n, i)| n * i.channels as usize),
            Ok(need),
            "{name}"
        );
    }
}

#[test]
fn truncated_last_frame() {
    let data = fixture(TONE);
    let offs = frame_offsets(&data);
    let (last, h) = *offs.last().unwrap();
    let cut = &data[..last + h.frame_len / 2];
    let run = decode_run(&mut boxed(), cut);
    assert_eq!(run.frames.len(), offs.len() - 1);
    assert!(run.frames.iter().all(|(_, r)| r.is_ok()));
    // The call at the last frame: Truncated, nothing before the frame to skip.
    let mut pcm = [0i16; 2 * 1152];
    let d = boxed().decode_frame(&cut[last..], &mut pcm);
    assert_eq!((d.used, d.result), (0, Err(DecodeError::Truncated)));
    // Junk before it is skipped: used = bytes before the frame.
    let mut junk = vec![0u8; 5];
    junk.extend_from_slice(&cut[last..]);
    let d = boxed().decode_frame(&junk, &mut pcm);
    assert_eq!((d.used, d.result), (5, Err(DecodeError::Truncated)));
    // No sync at all: all but the last 3 bytes (a possible header start) are skipped.
    let d = boxed().decode_frame(&[0u8; 10], &mut pcm);
    assert_eq!((d.used, d.result), (7, Err(DecodeError::Truncated)));
    let d = boxed().decode_frame(&[0xFF, 0xFB], &mut pcm);
    assert_eq!((d.used, d.result), (0, Err(DecodeError::Truncated)));
}

#[test]
fn part2_3_length_past_main_data_is_bad() {
    let clean = fixture(TONE);
    let offs = frame_offsets(&clean);
    let (at, h) = offs[5];
    assert!(!h.protected && h.channels() == 2 && !h.is_lsf());
    // Side info bits 0-19: main_data_begin (9), private_bits (3), scfsi (2 x 4); then granule 0
    // channel 0's part2_3_length (12).
    let side = at + 4;
    let first20 = u32::from_be_bytes(clean[side..side + 4].try_into().unwrap()) >> 12;
    let mut w = BitWriter::new();
    w.put(first20, 20);
    w.put(4095, 12);
    let mut data = clean.clone();
    data[side..side + 4].copy_from_slice(w.bytes());

    let want = frame_pcm(&clean);
    let mut dec = boxed();
    let mut pcm = [0i16; 2 * 1152];
    for (i, &(at, h)) in offs.iter().enumerate() {
        let d = dec.decode_frame(&data[at..], &mut pcm);
        assert_eq!(d.used, h.frame_len, "frame {i}");
        match i {
            5 => assert_eq!(d.result, Err(DecodeError::Bad)),
            _ => {
                let (n, _) = d.result.unwrap_or_else(|e| panic!("frame {i}: {e:?}"));
                // Frame 6's granule 0 overlaps the dropped frame and its granule 1 synthesises
                // over granule 0's subband samples (16-slot window); frame 7 on is exact.
                if i != 6 {
                    assert!(pcm[..2 * n] == want[i][..], "frame {i}");
                }
            }
        }
    }
}
