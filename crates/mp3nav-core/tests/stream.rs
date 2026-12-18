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
            hi = (x.frames as usize * h.samples_per_frame() + 529)
                .saturating_sub(x.padding as usize);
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
    for (name, path) in stream_fixtures()
        .into_iter()
        .filter(|(n, _)| !n.starts_with("valid/"))
    {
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
            assert!(
                (d - want as i64).abs() <= 1152,
                "{name}: duration {d} vs {want}"
            );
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
    let files = stream_fixtures();
    assert_eq!(
        files.len(),
        25,
        "16 valid + 8 container + 1 stream fixtures"
    );
    for (name, path) in files {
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
    let files = stream_fixtures();
    assert_eq!(
        files.len(),
        25,
        "16 valid + 8 container + 1 stream fixtures"
    );
    for (name, path) in files {
        let data = read(&path);
        let base = stream_all(&data, 8192, Reads::Whole, false, 1152);
        assert_eq!(base.open, Ok(()), "{name}");
        for &(w, r, fwd, cap) in &combos {
            let o = stream_all(&data, w, r, fwd, cap);
            let what = format!("{name} window {w} {r:?} forward {fwd} capacity {cap}");
            assert_eq!(o.open, Ok(()), "{what}");
            assert_eq!(
                (o.channels, o.rate, o.skipped),
                (base.channels, base.rate, base.skipped),
                "{what}"
            );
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
    let files: Vec<_> = stream_fixtures()
        .into_iter()
        .filter(|(n, _)| n.starts_with("valid/"))
        .collect();
    assert_eq!(files.len(), 16, "16 valid fixtures");
    for (name, path) in files {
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
    [
        (n >> 21) as u8 & 0x7F,
        (n >> 14) as u8 & 0x7F,
        (n >> 7) as u8 & 0x7F,
        n as u8 & 0x7F,
    ]
}

/// An ID3v2 tag whose body is `body`; with `footer` the flag 0x10 and a `3DI` footer.
fn id3v2(version: u8, body: &[u8], footer: bool) -> Vec<u8> {
    let flags = if footer { 0x10 } else { 0 };
    let mut t = b"ID3".to_vec();
    t.extend_from_slice(&[version, 0, flags]);
    t.extend_from_slice(&syncsafe(body.len()));
    t.extend_from_slice(body);
    if footer {
        t.extend_from_slice(b"3DI");
        t.extend_from_slice(&[version, 0, flags]);
        t.extend_from_slice(&syncsafe(body.len()));
    }
    t
}

/// APEv2 tag around `items`, with a header when `header` (the footer's flag bit 31 says so).
fn ape(items: &[u8], header: bool) -> Vec<u8> {
    let part = |flags: u32| {
        let mut t = b"APETAGEX".to_vec();
        t.extend_from_slice(&2000u32.to_le_bytes());
        t.extend_from_slice(&(items.len() as u32 + 32).to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&flags.to_le_bytes());
        t.extend_from_slice(&[0; 8]);
        t
    };
    let mut t = if header {
        part(0xA000_0000)
    } else {
        Vec::new()
    };
    t.extend_from_slice(items);
    t.extend(part(if header { 0x8000_0000 } else { 0 }));
    t
}

/// ID3v1: `TAG` then 125 bytes starting with `body`.
fn id3v1(body: &[u8]) -> Vec<u8> {
    let mut t = b"TAG".to_vec();
    t.extend_from_slice(body);
    t.resize(128, b' ');
    t
}

/// The tone fixture (no Xing tag) and a copy with APEv2 and ID3v1 tags after it, holding frames.
fn tone_with_tail_tags() -> (Vec<u8>, Vec<u8>) {
    let tone = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let (lo, lh) = *frame_offsets(&tone).last().unwrap();
    let frame = &tone[lo..lo + lh.frame_len];
    let mut data = tone.clone();
    data.extend(ape(frame, false));
    data.extend(id3v1(&frame[..125]));
    (tone, data)
}

#[test]
fn id3_and_ape_tags_are_skipped() {
    // Every tag body holds a real, compatible frame (or, in ID3v1's 125 bytes, a header), so a
    // tag that is not recognised and skipped whole decodes extra samples or changes `skipped`.
    let bare = fixture("container/lame_cbr128_stereo.mp3");
    let want = clean(&bare);
    let (lo, lh) = *frame_offsets(&bare).last().unwrap();
    let frame = &bare[lo..lo + lh.frame_len];
    // The footer of the first tag must be skipped too, or the second tag is not seen at all.
    let mut data = id3v2(4, frame, true);
    data.extend(id3v2(3, &[frame, frame].concat(), false));
    data.extend_from_slice(&bare);
    data.extend(ape(frame, true));
    data.extend(id3v1(&frame[..125]));
    let o = clean(&data);
    assert_eq!(o.open, Ok(()));
    assert!(o.pcm == want.pcm);
    assert_eq!((o.duration, o.exact, o.skipped), (want.duration, true, 0));

    // No Xing tag: the estimated duration uses the audio range without APEv2 and ID3v1 (here
    // 24,659 bytes at 128 kbit/s), also with the tags' frames inside them.
    let (tone, data) = tone_with_tail_tags();
    let o = clean(&data);
    let plain = clean(&tone);
    assert_eq!(o.duration, Some(tone.len() as u64 * 8 * 44_100 / 128_000));
    assert_eq!((o.duration, o.exact, o.skipped), (plain.duration, false, 0));
    assert!(o.pcm == plain.pcm);

    let art = fixture("container/id3v24_art_footer_vbr2_v1.mp3");
    let seek = stream_all(&art, 4096, Reads::Whole, false, 1152);
    let fwd = stream_all(&art, 4096, Reads::Whole, true, 1152);
    assert_eq!(fwd.count(), 88_200);
    assert_eq!(fwd.skipped, 0);
    assert!(fwd.pcm == seek.pcm);
}

#[test]
fn over_reporting_source_is_clamped() {
    for name in [
        "container/id3v24_art_footer_vbr2_v1.mp3",
        "container/lame_vbr2_joint.mp3",
    ] {
        let data = fixture(name);
        let a = clean(&data);
        let b = stream_all(&data, 4096, Reads::Over, false, 1152);
        assert_eq!(b.open, Ok(()), "{name}");
        assert_eq!(
            (b.duration, b.exact, b.skipped, b.end),
            (a.duration, a.exact, a.skipped, Ok(0)),
            "{name}"
        );
        assert!(b.pcm == a.pcm, "{name}");
    }
    // The tail read feeds the audio range: stale bytes would hide the trailing tags, which
    // shows in the estimated duration.
    let (_, data) = tone_with_tail_tags();
    let a = clean(&data);
    let b = stream_all(&data, 4096, Reads::Over, false, 1152);
    assert_eq!(
        (b.duration, b.exact, b.skipped),
        (a.duration, a.exact, a.skipped)
    );
    assert!(b.pcm == a.pcm);
}

#[test]
fn dropped_frames_keep_the_end_trim() {
    // R7: a dropped frame still takes its slot, leaving a gap instead of shifting the trim.
    let bare = fixture("container/lame_cbr128_stereo.mp3");
    let want = clean(&bare);
    assert_eq!(want.count(), 88_200);
    let mut data = bare.clone();
    // Audio frame 40 is frame 41 (frame 0 is the tag). Side info: main_data_begin 9, private 3,
    // scfsi 8, part2_3_length 12, then big_values 9 bits at side-info bits 32..41: set to 511.
    let at = frame_offsets(&bare)[41].0 + 4;
    data[at + 4] = 0xFF;
    data[at + 5] |= 0x80;
    let o = clean(&data);
    assert_eq!(o.open, Ok(()));
    assert!(o.skipped >= 1);
    assert_eq!(o.count(), 88_200 - o.skipped as usize * 1152);
    assert!(o.pcm[o.pcm.len() - 2000..] == want.pcm[want.pcm.len() - 2000..]);
    let before = (39 * 1152 - 1105) * 2;
    assert!(o.pcm[..before] == want.pcm[..before]);
    assert_eq!(o.tell, 88_200);
}

#[test]
fn ape_size_under_32_is_not_a_tag() {
    // A footer claiming a size below the footer's own 32 bytes is not a tag: the bytes decode
    // as what they are (junk after the tone), with the tone's duration, PCM and skips.
    // An exact-duration base (Info tag), so the outcome does not turn on how the estimated
    // duration would count the footer's bytes as audio.
    let base = fixture("container/lame_cbr128_stereo.mp3");
    let want = clean(&base);
    assert!(want.exact);
    let mut footer = ape(&[], false);
    footer[12..16].copy_from_slice(&16u32.to_le_bytes());
    let mut data = base.clone();
    data.extend_from_slice(&footer);
    let o = clean(&data);
    assert_eq!(o.open, Ok(()));
    assert_eq!(
        (o.duration, o.exact, o.skipped),
        (want.duration, want.exact, want.skipped)
    );
    assert!(o.pcm == want.pcm);
}

#[test]
fn incompatible_frame_marks_junk() {
    // R8a: after an incompatible frame is dropped, the next frame must be confirmed (SPEC 6.1,
    // After junk). A false sync right after the incompatible frame is therefore rejected by
    // the search instead of being decoded as a (bad) frame: it takes no slot and is not counted.
    let base = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let l2 = fixture("valid/l2_m1_192_stereo_sweep.mp3");
    let (loff, lh) = frame_offsets(&l2)[2];
    let (at, _) = frame_offsets(&base)[21];
    let mut fake = vec![0xFF, 0xFB, 0x90, 0x64];
    fake.resize(417, 0x55);
    let mut data = base[..at].to_vec();
    data.extend_from_slice(&l2[loff..loff + lh.frame_len]);
    data.extend_from_slice(&fake);
    data.extend_from_slice(&[0x55; 32]);
    data.extend_from_slice(&base[at..]);
    let a = clean(&base);
    let b = clean(&data);
    assert_eq!(b.open, Ok(()));
    assert!(b.pcm[..21 * 1152 * 2] == a.pcm[..21 * 1152 * 2]);
    // The incompatible frame, one frame starved by the reservoir drop the junk search causes,
    // and one more counted skip take two slots between them; the fake sync is rejected by the
    // search and counted nowhere. Without the junk marking it is decoded and dropped as BAD:
    // skipped 4 and three slots lost.
    assert_eq!(b.skipped, 3);
    assert_eq!(b.count(), a.count() - 2 * 1152);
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
    assert_eq!(
        (
            s.channels(),
            s.rate(),
            s.duration(),
            s.duration_exact(),
            s.tell()
        ),
        (0, 0, None, false, 0)
    );
    assert_eq!(s.skipped_frames(), 0);

    assert_eq!(s.open(&mut win, &mut src), Err(StreamError::Format));
    let junk = vec![0x55u8; 70_000];
    assert_eq!(
        s.open(&mut win, &mut MemorySource::new(&junk)),
        Err(StreamError::Format)
    );
    assert_eq!(s.read(&mut win, &mut src, &mut pcm), Err(StreamError::Arg));
    let base = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let mut small = vec![0u8; 4095];
    assert_eq!(
        s.open(&mut small, &mut MemorySource::new(&base)),
        Err(StreamError::Arg)
    );

    // One valid frame alone.
    let (off, h) = frame_offsets(&base)[0];
    let one = &base[off..off + h.frame_len];
    let o = stream_all(one, 4096, Reads::Whole, false, 1152);
    assert_eq!(o.open, Ok(()));
    assert_eq!(o.count(), 1152);

    // A capacity below one sample per channel is an argument error.
    let mut src = MemorySource::new(&base);
    s.open(&mut win, &mut src).unwrap();
    assert_eq!(
        s.read(&mut win, &mut src, &mut pcm[..1]),
        Err(StreamError::Arg)
    );
    assert_eq!(
        s.read(&mut win, &mut src, &mut pcm[..0]),
        Err(StreamError::Arg)
    );
}

#[test]
fn stream_size() {
    let n = std::mem::size_of::<Stream>();
    println!("size_of::<Stream>() = {n}");
    assert!(n <= 30_000, "{n}");
}

/// A `Stream` that has been used must open the next file as a fresh one does: nothing of the first
/// file (here the zero-run memo, from 3,000 zeros after the tag frame) may reach the second.
#[test]
fn reused_stream_opens_like_a_fresh_one() {
    let b = fixture("container/lame_cbr128_stereo.mp3");
    let start = id3v2_len(&b).map_or(0, |n| n as usize);
    let (at, h) = find_frame(&b[start..]).expect("a frame");
    let cut = start + at + h.frame_len;
    let mut a = b[..cut].to_vec();
    a.extend(std::iter::repeat(0u8).take(3000));
    a.extend_from_slice(&b[cut..]);
    let fresh = clean(&b);
    assert_eq!(fresh.open, Ok(()));

    let mut win = vec![0u8; 8192];
    let mut s = Box::new(Stream::default());
    let mut src = source(&a, Reads::Whole, false);
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    let mut buf = vec![0i16; 1152 * 2];
    while s.read(&mut win, &mut src, &mut buf).expect("read") > 0 {}

    let mut src = source(&b, Reads::Whole, false);
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    assert_eq!(
        (s.duration(), s.duration_exact(), s.skipped_frames()),
        (fresh.duration, fresh.exact, fresh.skipped)
    );
    let mut pcm = Vec::new();
    loop {
        let n = s.read(&mut win, &mut src, &mut buf).expect("read");
        if n == 0 {
            break;
        }
        pcm.extend_from_slice(&buf[..n * 2]);
    }
    assert_eq!(pcm, fresh.pcm);
}

/// The zero runs a stream remembers outlive its last read, so `open` must forget them. Here the
/// first file ends in a candidate whose look-ahead lands in zeros running to the end (a run the
/// stream remembers), and the second has 0x01 bytes there. On a forward-only source `open` does
/// not seek, so nothing but `open` itself clears what the first file left.
#[test]
fn reused_stream_forgets_the_zero_runs() {
    let tone = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let ending = |fill: u8| {
        let mut v = tone.clone();
        v.push(0x01);
        v.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        v.extend(std::iter::repeat_n(0x55, 413));
        v.extend(std::iter::repeat_n(fill, 2000));
        v
    };
    let (a, b) = (ending(0x00), ending(0x01));
    let fresh = stream_all(&b, 8192, Reads::Whole, true, 1152);
    assert_eq!(fresh.open, Ok(()));

    let mut win = vec![0u8; 8192];
    let mut s = Box::new(Stream::default());
    let mut buf = vec![0i16; 1152 * 2];
    let mut src = source(&a, Reads::Whole, true);
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    while s.read(&mut win, &mut src, &mut buf).expect("read") > 0 {}

    let mut src = source(&b, Reads::Whole, true);
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    let mut pcm = Vec::new();
    loop {
        let n = s.read(&mut win, &mut src, &mut buf).expect("read");
        if n == 0 {
            break;
        }
        pcm.extend_from_slice(&buf[..n * 2]);
    }
    assert_eq!(
        (pcm.len(), s.skipped_frames()),
        (fresh.pcm.len(), fresh.skipped)
    );
    assert!(pcm == fresh.pcm);
}

#[test]
fn first_frame_limit_counts_bytes_after_the_tags() {
    // The first frame's header must fit in the first 131,072 bytes after the ID3v2 tags:
    // 131,068 junk bytes open, 131,069 are FORMAT, with or without a tag in front (plan 4,
    // task 4). 65,536 junk bytes open: the HydrogenAudio pack's
    // `09_stream_damage-garbage_64k_before_first_frame` failed at the old 65,536 limit.
    let tone = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let want = clean(&tone);
    for n in [65_536usize, 131_068, 131_069] {
        let opens = n != 131_069;
        let mut data = vec![0x55u8; n];
        data.extend_from_slice(&tone);
        let o = clean(&data);
        if opens {
            assert_eq!(o.open, Ok(()), "{n} junk bytes");
            assert!(o.pcm == want.pcm, "{n} junk bytes");
        } else {
            assert_eq!(o.open, Err(StreamError::Format), "{n} junk bytes");
        }
        let mut tagged = id3v2(4, &[], false);
        tagged.resize(tagged.len() + n, 0x55);
        tagged.extend_from_slice(&tone);
        let o = clean(&tagged);
        if opens {
            assert_eq!(o.open, Ok(()), "tag + {n} junk bytes");
            assert!(o.pcm == want.pcm, "tag + {n} junk bytes");
        } else {
            assert_eq!(o.open, Err(StreamError::Format), "tag + {n} junk bytes");
        }
    }
}

#[test]
fn vbri_tag_frame_is_not_played() {
    // A VBR file whose first frame holds a Fraunhofer VBRI tag (here in place of the Xing tag
    // at byte 36) plays as its audio frames alone, untrimmed: VBRI has no padding field. The
    // duration is exact from the tag's frame count, 79 frames with the tag frame, 78 without.
    // The HydrogenAudio pack's `13_extended-vbri_fraunhofer_layout.mp3` played the tag frame as
    // 1,152 silent samples.
    let data = fixture("container/lame_vbr2_joint.mp3");
    let audio_at = frame_offsets(&data)[1].0;
    let twin = clean(&data[audio_at..]);
    assert_eq!(twin.pcm.len(), 78 * 1152 * 2);

    let mut vbri = data.clone();
    vbri[36..40].copy_from_slice(b"VBRI");
    vbri[40..46].copy_from_slice(&[0, 1, 0x08, 0xD1, 0, 75]);
    vbri[46..50].copy_from_slice(&27_902u32.to_be_bytes());
    vbri[50..54].copy_from_slice(&79u32.to_be_bytes());
    let o = clean(&vbri);
    assert_eq!(o.open, Ok(()));
    assert_eq!(o.pcm.len(), twin.pcm.len());
    assert!(o.pcm == twin.pcm);
    assert_eq!((o.duration, o.exact), (Some(78 * 1152), true));
}

/// A source of one repeated frame, `len` bytes long (past 4 GiB in the test below).
struct Repeat {
    frame: Vec<u8>,
    len: u64,
    pos: u64,
}

impl mp3nav_core::stream::source::Source for Repeat {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let mut done = 0usize;
        while done < buf.len() && self.pos < self.len {
            let at = (self.pos as usize) % self.frame.len();
            let n = (self.frame.len() - at)
                .min(buf.len() - done)
                .min((self.len - self.pos) as usize);
            if let (Some(d), Some(s)) = (buf.get_mut(done..done + n), self.frame.get(at..at + n)) {
                d.copy_from_slice(s);
            }
            done += n;
            self.pos += n as u64;
        }
        done
    }

    fn len(&self) -> Option<u64> {
        Some(self.len)
    }

    fn seek(&mut self, pos: u64) -> bool {
        if pos <= self.len {
            self.pos = pos;
            true
        } else {
            false
        }
    }
}

#[test]
fn stream_offsets_past_4_gib() {
    // A stream over a source longer than 4 GiB: open, the first reads and a seek to the last
    // frame all work with u64 offsets (plan 4, task 4).
    let tone = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let (off, h) = frame_offsets(&tone)[0];
    let frame = tone[off..off + h.frame_len].to_vec();
    let mut dec = Box::new(Decoder::new());
    let mut want = vec![0i16; 2304];
    let (n, _) = dec
        .decode_frame(&frame, &mut want)
        .result
        .expect("the frame decodes");
    want.truncate(n * 2);
    let len = (1u64 << 32) + 10 * frame.len() as u64;
    let mut src = Repeat { frame, len, pos: 0 };
    let mut win = vec![0u8; 8192];
    let mut s = Box::new(Stream::default());
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    assert_eq!((s.channels(), s.rate()), (2, 44_100));
    let duration = s.duration().expect("seekable: estimated");
    assert!(duration > (1u64 << 32) / 2, "duration {duration}");
    let mut pcm = vec![0i16; 2304];
    assert_eq!(s.read(&mut win, &mut src, &mut pcm), Ok(1152));
    assert_eq!(&pcm[..want.len()], &want[..]);
    // Decoding the same frame again and again reaches the steady state the seek's pre-roll
    // (up to 10 frames) reaches before the landing frame.
    for _ in 0..12 {
        let (n2, _) = dec
            .decode_frame(&src.frame, &mut want)
            .result
            .expect("the frame decodes again");
        assert_eq!(n2, 1152);
    }
    // Seek to the last frame: the landing offset is past 4 GiB.
    assert_eq!(s.seek(&mut win, &mut src, duration - 1152), Ok(()));
    let tell = s.tell();
    assert!(
        tell.abs_diff(duration - 1152) <= 1152,
        "tell {tell}, duration {duration}"
    );
    let n = s.read(&mut win, &mut src, &mut pcm).expect("read");
    assert!(n > 0 && n <= 1152, "read {n}");
    // The estimated duration lands mid-frame: what reads out is the steady frame's tail.
    let skip = (1152 - n as usize) * 2;
    assert_eq!(&pcm[..n as usize * 2], &want[skip..skip + n as usize * 2]);
}

#[test]
fn seek_past_end_source_ends_cleanly() {
    // A seekable source that accepts seeks past the end: the stream still ends cleanly, and a
    // seek clamped to the duration reads 0 (plan 4, task 4).
    let tone = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let want = clean(&tone);
    let mut win = vec![0u8; 8192];
    let mut s = Box::new(Stream::default());
    let mut src = SeekPastEnd {
        data: &tone,
        pos: 0,
    };
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    let mut pcm = Vec::new();
    let mut buf = vec![0i16; 2304];
    loop {
        let n = s.read(&mut win, &mut src, &mut buf).expect("read");
        if n == 0 {
            break;
        }
        pcm.extend_from_slice(&buf[..n as usize * 2]);
    }
    assert!(pcm == want.pcm);
    assert_eq!(s.seek(&mut win, &mut src, u64::MAX), Ok(()));
    // Clamped to the estimated duration, which can sit a couple of samples before the last
    // decoded sample: those read out, then the end is clean.
    let mut rest = Vec::new();
    loop {
        let n = s.read(&mut win, &mut src, &mut buf).expect("read");
        if n == 0 {
            break;
        }
        rest.extend_from_slice(&buf[..n as usize * 2]);
    }
    assert!(rest.len() <= 1152 * 2, "rest {} samples", rest.len() / 2);
    assert!(
        want.pcm.ends_with(&rest),
        "post-seek PCM is the tail of the full decode"
    );
}
