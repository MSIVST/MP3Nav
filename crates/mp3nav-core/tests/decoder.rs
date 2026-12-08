//! Layer III frame decoder (SPEC 6): frame API results, state, starvation and damaged side info.
mod common;
use common::*;
use mp3nav_core::decoder::{DecodeError, Decoder, FrameInfo};
use mp3nav_core::header::{Header, Version};

const TONE: &str = "m1_cbr128_stereo_tone.mp3";

fn fixture(name: &str) -> Vec<u8> {
    read(fixtures().join("valid").join(name))
}

fn boxed() -> Box<Decoder> {
    Box::new(Decoder::new())
}

fn samples_per_channel(h: &Header) -> usize {
    if h.version == Version::Mpeg1 { 1152 } else { 576 }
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
                assert!(starved.contains(&i), "{name} frame {i}: Bad but not starved");
            }
            Ok((n, info)) => {
                assert!(!starved.contains(&i), "{name} frame {i}: starved but Ok");
                if granules >= 2 {
                    let got = &pcm[..n * info.channels as usize];
                    assert!(got == &clean[i][..], "{name} frame {i}: PCM differs from clean");
                }
                granules += n / 576;
            }
        }
    }
    starved.len()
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
            dec.decode_frame(&data[at..], &mut pcm).result.expect("clean frame");
        }
        dec.reset();
        let bad_reset = check_recovery(&name, &data, &mut dec, 10);
        println!("{name}: {bad} Bad after a start at frame 3, {bad_reset} after a reset at 10");
        if *name == *TONE {
            assert!(bad <= 2 && bad_reset <= 2, "{name}: {bad}, {bad_reset}");
        }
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
        let (n, info) = dec.decode_frame(&data[at..], &mut pcm).result.expect("decoded");
        assert_eq!(info.crc_ok, Some(i != 5), "frame {i}");
        assert!(pcm[..2 * n] == want[i][..], "frame {i}");
    }
}

#[test]
fn layer2_is_bad_for_now() {
    let mut n = 0;
    for name in ["l2_m1_192_stereo_sweep.mp3", "l2_m2_64_22k_stereo_sweep.mp3"] {
        let data = fixture(name);
        let mut dec = boxed();
        let mut pcm = [0i16; 2 * 1152];
        for &(at, h) in &frame_offsets(&data) {
            let d = dec.decode_frame(&data[at..], &mut pcm);
            assert_eq!(d.result, Err(DecodeError::Bad), "{name} at {at}");
            assert_eq!(d.used, h.frame_len, "{name} at {at}");
            n += 1;
        }
    }
    assert!(n > 50);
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
        assert_eq!(d.result.map(|(n, i)| n * i.channels as usize), Ok(need), "{name}");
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
