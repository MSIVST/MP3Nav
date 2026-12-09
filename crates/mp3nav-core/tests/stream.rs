//! The stream API (SPEC 6.1, 8): open and read over the fixtures and synthetic damage.
mod common;

use common::*;
use mp3nav_core::decoder::Decoder;
use mp3nav_core::header::find_frame;
use mp3nav_core::stream::source::MemorySource;
use mp3nav_core::stream::tags::{id3v2_len, trailing_tags_len};
use mp3nav_core::stream::xing;
use mp3nav_core::stream::{Stream, StreamError};

fn fixture(name: &str) -> Vec<u8> {
    read(fixtures().join(name))
}

fn clean(data: &[u8]) -> Out {
    stream_all(data, 8192, Reads::Whole, false, 1152)
}

/// What the frame decoder gives from the first audio frame to the audio range end, cut by SPEC
/// 6.1's gapless rule: [D + 529, F x spf + 529 - P) with the LAME extension, all of it without.
fn reference(data: &[u8]) -> (Vec<i16>, u8) {
    let mut start = 0;
    while let Some(n) = id3v2_len(&data[start..]) {
        start += n as usize;
    }
    let tail = &data[data.len().saturating_sub(160)..];
    let end = data.len() - trailing_tags_len(tail, data.len() as u64) as usize;
    let (at, h) = find_frame(&data[start..end]).expect("a frame");
    let first = start + at;
    let tag = xing::parse(&data[first..first + h.frame_len], &h);
    let audio = first + if tag.is_some() { h.frame_len } else { 0 };
    let run = decode_run(&mut Box::new(Decoder::new()), &data[audio..end]);
    let ch = h.channels();
    let (mut lo, mut hi) = (0usize, usize::MAX);
    if let Some(x) = tag.filter(|x| x.lame) {
        lo = x.delay as usize + 529;
        if x.frames > 0 {
            hi = (x.frames as usize * h.samples_per_frame() + 529).saturating_sub(x.padding as usize);
        }
    }
    let n = run.pcm.len() / ch;
    let (lo, hi) = (lo.min(n), hi.min(n).max(lo.min(n)));
    (run.pcm[lo * ch..hi * ch].to_vec(), ch as u8)
}

#[test]
fn container_counts_match_manifest() {
    let manifest = std::fs::read_to_string(fixtures().join("container/manifest.json")).unwrap();
    let cases = &manifest[manifest.find("\"cases\"").unwrap()..];
    let mut seen = 0;
    for (name, path) in stream_fixtures().into_iter().filter(|(n, _)| !n.starts_with("valid/")) {
        let stem = name.rsplit('/').next().unwrap().trim_end_matches(".mp3");
        let manifest_dir = if name.starts_with("stream/") {
            std::fs::read_to_string(fixtures().join("stream/manifest.json")).unwrap()
        } else {
            cases.to_string()
        };
        let obj_at = manifest_dir.find(&format!("\"{stem}\": {{")).unwrap();
        let obj = &manifest_dir[obj_at..];
        let obj = &obj[..obj.find('}').unwrap()];
        let want: usize = manifest_field(obj, "ffmpeg_samples").parse().unwrap();
        let o = clean(&read(&path));
        assert_eq!(o.open, Ok(()), "{name}");
        assert_eq!(o.count(), want, "{name}");
        if stem.contains("_t_") || stem.starts_with("lame_t_") {
            // No tag: estimated from the bitrate, within one frame.
            assert!(!o.exact, "{name}");
            let d = o.duration.expect(&name) as i64;
            assert!((d - want as i64).abs() <= 1152, "{name}: duration {d} vs {want}");
        } else {
            assert_eq!(o.duration, Some(want as u64), "{name}");
            assert!(o.exact, "{name}");
        }
        seen += 1;
    }
    assert_eq!(seen, 9);
}

#[test]
fn stream_pcm_equals_frame_decoder_trimmed() {
    for (name, path) in stream_fixtures() {
        let data = read(&path);
        let (want, ch) = reference(&data);
        let o = clean(&data);
        assert_eq!(o.open, Ok(()), "{name}");
        assert_eq!(o.channels, ch, "{name}");
        assert_eq!(o.pcm.len(), want.len(), "{name}: length");
        assert!(o.pcm == want, "{name}: PCM differs");
    }
}

#[test]
fn input_paths_are_identical() {
    let mut combos = vec![];
    for w in [4096, 8192, 65536] {
        combos.push((w, Reads::Whole, false, 1152));
    }
    for r in [Reads::One, Reads::Ragged] {
        combos.push((8192, r, false, 1152));
    }
    for c in [1, 7, 4096] {
        combos.push((8192, Reads::Whole, false, c));
    }
    combos.push((8192, Reads::Whole, true, 1152));
    combos.push((4096, Reads::One, true, 1));
    combos.push((65536, Reads::Ragged, true, 7));
    for (name, path) in stream_fixtures() {
        let data = read(&path);
        let base = stream_all(&data, 8192, Reads::Whole, false, 1152);
        assert_eq!(base.open, Ok(()), "{name}");
        for &(w, r, fwd, cap) in &combos {
            let o = stream_all(&data, w, r, fwd, cap);
            let what = format!("{name} window {w} {r:?} forward {fwd} capacity {cap}");
            assert_eq!(o.open, Ok(()), "{what}");
            assert_eq!((o.channels, o.rate, o.skipped), (base.channels, base.rate, base.skipped), "{what}");
            assert!(o.pcm == base.pcm, "{what}: PCM");
            assert_eq!(o.end, Ok(0), "{what}");
            if fwd {
                let tagged = !name.contains("_t_") && base.exact;
                assert_eq!(o.duration.is_some(), tagged, "{what}: duration");
                if tagged {
                    assert_eq!(o.duration, base.duration, "{what}");
                }
            } else {
                assert_eq!((o.duration, o.exact), (base.duration, base.exact), "{what}");
            }
        }
    }
}

#[test]
fn zero_gaps_give_clean_output() {
    for (name, path) in stream_fixtures().into_iter().filter(|(n, _)| n.starts_with("valid/")) {
        let data = read(&path);
        let mut gapped = Vec::new();
        let frames = frame_offsets(&data);
        let mut at = 0;
        for (i, (off, h)) in frames.iter().enumerate() {
            gapped.extend_from_slice(&data[at..off + h.frame_len]);
            gapped.resize(gapped.len() + (i + 1) % 3, 0);
            at = off + h.frame_len;
        }
        gapped.extend_from_slice(&data[at..]);
        let a = clean(&data);
        let b = clean(&gapped);
        assert_eq!(b.open, Ok(()), "{name}");
        assert_eq!(b.count(), a.count(), "{name}");
        assert_eq!(b.skipped, a.skipped, "{name}");
        assert!(b.pcm == a.pcm, "{name}: PCM");
    }
}

#[test]
fn crc_tag_case() {
    let o = clean(&fixture("stream/lame_cbr128_crc.mp3"));
    assert_eq!(o.open, Ok(()));
    assert_eq!(o.count(), 44_100);
    assert_eq!(o.duration, Some(44_100));
    assert!(o.exact);
}

#[test]
fn joined_files_case() {
    let one = fixture("container/lame_vbr2_joint.mp3");
    let single = clean(&one);
    assert_eq!(single.count(), 88_200);
    let mut joined = one.clone();
    joined.extend_from_slice(&one);
    let o = clean(&joined);
    assert_eq!(o.count(), (2 * 78 + 1) * 1152 - 1105);
    assert!(!o.exact);
    assert!(o.pcm[..88_200 * 2] == single.pcm[..]);
    let second = (78 + 1) * 1152 * 2;
    assert!(o.pcm[second..second + 88_200 * 2] == single.pcm[..]);
    // A forward-only source cannot see the join: it plays to the tag's length.
    let f = stream_all(&joined, 8192, Reads::Whole, true, 1152);
    assert_eq!(f.count(), 88_200);
    assert!(f.pcm == single.pcm);
}

fn syncsafe(n: usize) -> [u8; 4] {
    [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
}

fn id3v2(version: u8, flags: u8, body: usize, footer: bool) -> Vec<u8> {
    let mut t = b"ID3".to_vec();
    t.extend_from_slice(&[version, 0, flags]);
    t.extend_from_slice(&syncsafe(body));
    // Body bytes that look like frame headers would still be skipped whole.
    t.resize(10 + body, 0xFF);
    if footer {
        t.extend_from_slice(b"3DI");
        t.extend_from_slice(&[version, 0, flags]);
        t.extend_from_slice(&syncsafe(body));
    }
    t
}

#[test]
fn id3_and_ape_tags_are_skipped() {
    let bare = fixture("container/lame_cbr128_stereo.mp3");
    let want = clean(&bare);
    let mut data = id3v2(3, 0, 300, false);
    data.extend(id3v2(4, 0x10, 77, true));
    data.extend_from_slice(&bare);
    // APEv2 with a header, then ID3v1.
    let items = vec![0x41u8; 20];
    let le = |n: u32| n.to_le_bytes();
    let ape = |flags: u32| {
        let mut t = b"APETAGEX".to_vec();
        t.extend_from_slice(&le(2000));
        t.extend_from_slice(&le(items.len() as u32 + 32));
        t.extend_from_slice(&le(1));
        t.extend_from_slice(&le(flags));
        t.extend_from_slice(&[0; 8]);
        t
    };
    data.extend(ape(0xA000_0000));
    data.extend_from_slice(&items);
    data.extend(ape(0x8000_0000));
    data.extend_from_slice(b"TAG");
    data.resize(data.len() + 125, b'x');
    let o = clean(&data);
    assert_eq!(o.open, Ok(()));
    assert!(o.pcm == want.pcm);
    assert_eq!((o.duration, o.exact, o.skipped), (want.duration, true, 0));

    let art = fixture("container/id3v24_art_footer_vbr2_v1.mp3");
    let seek = stream_all(&art, 4096, Reads::Whole, false, 1152);
    let fwd = stream_all(&art, 4096, Reads::Whole, true, 1152);
    assert_eq!(fwd.count(), 88_200);
    assert_eq!(fwd.skipped, 0);
    assert!(fwd.pcm == seek.pcm);
}

#[test]
fn incompatible_frames_are_skipped() {
    let base = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let l2 = fixture("valid/l2_m1_192_stereo_sweep.mp3");
    let (loff, lh) = frame_offsets(&l2)[2];
    let (at, _) = frame_offsets(&base)[21];
    let mut data = base[..at].to_vec();
    data.extend_from_slice(&l2[loff..loff + lh.frame_len]);
    data.extend_from_slice(&base[at..]);
    let a = clean(&base);
    let b = clean(&data);
    assert_eq!(b.open, Ok(()));
    assert!(b.skipped >= 1, "skipped {}", b.skipped);
    assert_eq!(b.count(), a.count() - (b.skipped as usize - 1) * 1152);
    assert!(b.pcm[..21 * 1152 * 2] == a.pcm[..21 * 1152 * 2]);
}

/// Inserts `junk` before frame 10 of the tone file; returns (clean, damaged) runs.
fn with_junk_before_frame_10(junk: &[u8]) -> (Out, Out) {
    let base = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let (at, _) = frame_offsets(&base)[10];
    let mut data = base[..at].to_vec();
    data.extend_from_slice(junk);
    data.extend_from_slice(&base[at..]);
    (clean(&base), clean(&data))
}

#[test]
fn false_sync_after_junk_is_rejected() {
    // Non-zero bytes come before the fake header, so it must be confirmed, and is not.
    let mut junk = vec![0x55; 4];
    junk.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    junk.resize(64, 0x55);
    let (a, b) = with_junk_before_frame_10(&junk);
    assert_eq!(b.open, Ok(()));
    assert!(b.skipped <= 2, "skipped {}", b.skipped);
    // Nothing is decoded from the fake header: only whole real frames are lost.
    assert_eq!(b.count(), a.count() - b.skipped as usize * 1152);
    assert!(b.pcm[..10 * 1152 * 2] == a.pcm[..10 * 1152 * 2]);
}

#[test]
fn damaged_frame_at_expected_position_is_dropped() {
    // The fake header starts right after frame 10, so no junk was skipped before it and SPEC
    // 6.1 does not ask for confirmation: it is decoded and dropped as BAD (1), then the junk
    // tail drops the reservoir and starves the next real frames.
    let mut junk = vec![0xFF, 0xFB, 0x90, 0x64];
    junk.resize(64, 0x55);
    let (a, b) = with_junk_before_frame_10(&junk);
    assert_eq!(b.open, Ok(()));
    assert!(b.skipped <= 3, "skipped {}", b.skipped);
    assert_eq!(b.count(), a.count() - b.skipped as usize * 1152);
    assert!(b.pcm[..10 * 1152 * 2] == a.pcm[..10 * 1152 * 2]);
}

#[test]
fn stream_end_cases() {
    let base = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let want = clean(&base);
    let frames = frame_offsets(&base);
    let (last, h) = *frames.last().unwrap();
    let cut = clean(&base[..last + h.frame_len / 2]);
    assert_eq!(cut.count(), want.count() - 1152);
    assert_eq!(cut.skipped, 1);
    assert!(cut.pcm[..] == want.pcm[..cut.pcm.len()]);

    let mut padded = base.clone();
    padded.extend_from_slice(&[0, 0, 0]);
    let p = clean(&padded);
    assert!(p.pcm == want.pcm);
    assert_eq!(p.skipped, 0);

    // After the end, every read returns 0.
    let mut win = vec![0u8; 4096];
    let mut src = MemorySource::new(&base);
    let mut s = Box::new(Stream::default());
    s.open(&mut win, &mut src).unwrap();
    let mut pcm = vec![0i16; 2304];
    while s.read(&mut win, &mut src, &mut pcm).unwrap() > 0 {}
    for _ in 0..5 {
        assert_eq!(s.read(&mut win, &mut src, &mut pcm), Ok(0));
    }
}

#[test]
fn open_errors() {
    let mut win = vec![0u8; 8192];
    let mut pcm = vec![0i16; 2304];
    let mut s = Box::new(Stream::default());
    // Closed: read is an argument error, the accessors give zeros.
    let mut src = MemorySource::new(&[]);
    assert_eq!(s.read(&mut win, &mut src, &mut pcm), Err(StreamError::Arg));
    assert_eq!((s.channels(), s.rate(), s.duration(), s.duration_exact(), s.tell()), (0, 0, None, false, 0));
    assert_eq!(s.skipped_frames(), 0);

    assert_eq!(s.open(&mut win, &mut src), Err(StreamError::Format));
    let junk = vec![0x55u8; 70_000];
    assert_eq!(s.open(&mut win, &mut MemorySource::new(&junk)), Err(StreamError::Format));
    assert_eq!(s.read(&mut win, &mut src, &mut pcm), Err(StreamError::Arg));
    let base = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let mut small = vec![0u8; 4095];
    assert_eq!(s.open(&mut small, &mut MemorySource::new(&base)), Err(StreamError::Arg));

    // One valid frame alone.
    let (off, h) = frame_offsets(&base)[0];
    let one = &base[off..off + h.frame_len];
    let o = stream_all(one, 4096, Reads::Whole, false, 1152);
    assert_eq!(o.open, Ok(()));
    assert_eq!(o.count(), 1152);

    // A capacity below one sample per channel is an argument error.
    let mut src = MemorySource::new(&base);
    s.open(&mut win, &mut src).unwrap();
    assert_eq!(s.read(&mut win, &mut src, &mut pcm[..1]), Err(StreamError::Arg));
    assert_eq!(s.read(&mut win, &mut src, &mut pcm[..0]), Err(StreamError::Arg));
}

#[test]
fn stream_size() {
    let n = std::mem::size_of::<Stream>();
    println!("size_of::<Stream>() = {n}");
    assert!(n <= 30_000, "{n}");
}
