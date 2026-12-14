//! Stream seek (SPEC 6.1, Seek) and the stream's behaviour on damaged input (SPEC 7).
mod common;

use common::*;
use mp3nav_core::header::find_frame;
use mp3nav_core::stream::source::MemorySource;
use mp3nav_core::stream::tags::id3v2_len;
use mp3nav_core::stream::xing;
use mp3nav_core::stream::{Stream, StreamError};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

fn full(data: &[u8]) -> Out {
    stream_all(data, 8192, Reads::Whole, false, 1152)
}

/// A stream opened over `data`, with its window and source.
struct Open<'a> {
    s: Box<Stream>,
    win: Vec<u8>,
    src: Dyn<'a>,
}

impl<'a> Open<'a> {
    fn new(data: &'a [u8], window: usize, forward: bool) -> Self {
        let mut o = Open {
            s: Box::default(),
            win: vec![0; window],
            src: source(data, Reads::Whole, forward),
        };
        assert_eq!(o.s.open(&mut o.win, &mut o.src), Ok(()));
        o
    }

    fn read(&mut self, cap: usize) -> Result<Vec<i16>, StreamError> {
        let mut buf = vec![0i16; cap * self.s.channels() as usize];
        let n = self.s.read(&mut self.win, &mut self.src, &mut buf)?;
        buf.truncate(n * self.s.channels() as usize);
        Ok(buf)
    }

    /// Interleaved PCM until `read` returns 0, or until `limit` samples per channel when given.
    fn read_to_end(&mut self, limit: Option<usize>) -> Vec<i16> {
        let ch = self.s.channels() as usize;
        let mut v = Vec::new();
        for _ in 0..1_000_000 {
            let want = limit.map_or(1152, |l| (l * ch).saturating_sub(v.len()) / ch);
            if want == 0 {
                return v;
            }
            let got = self.read(want.min(1152)).expect("read");
            if got.is_empty() {
                return v;
            }
            v.extend(got);
        }
        panic!("read loop did not end");
    }

    fn seek(&mut self, sample: u64) -> Result<(), StreamError> {
        self.s.seek(&mut self.win, &mut self.src, sample)
    }
}

fn by_name(name: &str) -> Vec<u8> {
    let (_, p) = stream_fixtures()
        .into_iter()
        .find(|(n, _)| n.contains(name))
        .expect(name);
    read(p)
}

/// (samples per frame, the first frame's tag) of `data`.
fn first_frame(data: &[u8]) -> (u64, Option<xing::Xing>) {
    let mut start = 0;
    while let Some(n) = id3v2_len(&data[start..]) {
        start += n as usize;
    }
    let (at, h) = find_frame(&data[start..]).expect("a frame");
    let tag = xing::parse(&data[start + at..start + at + h.frame_len], &h);
    (h.samples_per_frame() as u64, tag)
}

/// Where the audio begins: the end of the ID3v2 tags.
fn audio_start(data: &[u8]) -> usize {
    let mut start = 0;
    while let Some(n) = id3v2_len(&data[start..]) {
        start += n as usize;
    }
    start
}

#[test]
fn seek_zero_replays_exactly() {
    for (name, path) in stream_fixtures() {
        let data = read(&path);
        let f = full(&data);
        assert_eq!(f.open, Ok(()), "{name}");
        let mut o = Open::new(&data, 8192, false);
        let half = o.read_to_end(Some(f.count() / 2));
        assert_eq!(
            half.len(),
            f.pcm.len() / 2 / f.channels as usize * f.channels as usize,
            "{name}"
        );
        assert_eq!(o.seek(0), Ok(()), "{name}");
        assert_eq!(o.s.tell(), 0, "{name}");
        assert_eq!(o.s.duration(), f.duration, "{name}");
        let again = o.read_to_end(None);
        assert!(
            again == f.pcm,
            "{name}: output after seek(0) differs ({} vs {})",
            again.len(),
            f.pcm.len()
        );
        assert_eq!(o.s.skipped_frames(), f.skipped, "{name}");
        assert_eq!(o.s.tell(), f.tell, "{name}");
        // And again from the end of the stream.
        assert_eq!(o.seek(0), Ok(()), "{name}");
        assert_eq!(o.s.tell(), 0, "{name}");
        let third = o.read_to_end(None);
        assert!(
            third == f.pcm,
            "{name}: output after seek(0) from the end differs"
        );
        assert_eq!(o.s.skipped_frames(), f.skipped, "{name}");
        assert_eq!(o.s.tell(), f.tell, "{name}");
    }
}

/// Whether the file is CBR for the seek test: an `Info` tag or no tag.
fn is_cbr(data: &[u8]) -> bool {
    !first_frame(data).1.is_some_and(|x| x.vbr)
}

#[test]
fn cbr_seeks_are_sample_exact() {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for (name, path) in stream_fixtures() {
        let stem = name.rsplit('/').next().unwrap();
        let data = read(&path);
        let wanted = match name.split('/').next().unwrap() {
            "valid" => stem.contains("cbr") || stem.starts_with("l2_"),
            _ => is_cbr(&data),
        };
        if wanted {
            files.push((name, data));
        }
    }
    assert!(files.len() >= 8, "only {} CBR files", files.len());
    for (name, data) in files {
        let f = full(&data);
        let (spf, _) = first_frame(&data);
        let d = f.duration.expect(&name);
        let ch = f.channels as usize;
        for t in [1, spf - 1, spf, 10 * spf + 3, d / 2, d - 1] {
            let mut o = Open::new(&data, 8192, false);
            assert_eq!(o.seek(t), Ok(()), "{name} seek {t}");
            assert_eq!(o.s.tell(), t, "{name} tell after seek {t}");
            let got = o.read_to_end(None);
            assert!(
                t as usize <= f.count(),
                "{name}: target {t} past the output {}",
                f.count()
            );
            assert!(
                got == f.pcm[t as usize * ch..],
                "{name}: output after seek {t} differs from full[t..]"
            );
            assert_eq!(o.s.skipped_frames(), 0, "{name} seek {t}");
        }
    }
}

/// After `seek(t)` and a read to the end, the output must equal `full[t + m * spf..]` over their
/// whole overlap for exactly one `m` within `-max..=max`, and the overlap must be at least 2,048
/// samples; returns that `m`, or `None`. `tell()` must be `t` right after the seek.
fn landing(data: &[u8], f: &Out, t: u64, max: i64, joined: bool, name: &str) -> Option<i64> {
    let (spf, tag) = first_frame(data);
    let spf = spf as i64;
    let ch = f.channels as usize;
    let mut o = Open::new(data, 8192, false);
    assert_eq!(o.seek(t), Ok(()), "{name} seek {t}");
    assert_eq!(o.s.tell(), t, "{name} tell after seek {t}");
    let got = o.read_to_end(None);
    let mut found = Vec::new();
    for m in -max..=max {
        let Ok(at) = usize::try_from(t as i64 + m * spf) else {
            continue;
        };
        let Some(rest) = f.pcm.get(at * ch..) else {
            continue;
        };
        let n = rest.len().min(got.len());
        if n >= 2048 * ch && rest[..n] == got[..n] {
            found.push(m);
        }
    }
    assert!(
        found.len() <= 1,
        "{name}: seek {t} matches several offsets {found:?}"
    );
    let m = found.first().copied()?;
    // The length after the seek (R14c): the end bound applies at the estimated position.
    // T is the output-numbered end of the frames, L the full output length.
    let lo = tag
        .filter(|x| x.lame)
        .map_or(0, |x| i64::from(x.delay) + 529);
    let audio_frames =
        (frame_offsets(&data[audio_start(data)..]).len() - usize::from(tag.is_some())) as i64;
    let end = audio_frames * spf - lo - m * spf;
    let bound = tag.is_some_and(|x| x.lame && x.frames > 0) && !joined;
    let want = if bound {
        end.min(f.count() as i64)
    } else {
        end
    } - t as i64;
    assert_eq!(
        got.len() as i64 / ch as i64,
        want,
        "{name}: output length after seek {t} (m = {m})"
    );
    Some(m)
}

fn landings(stems: &[&str], max: i64) {
    let mut missed = Vec::new();
    for stem in stems {
        let data = by_name(stem);
        let f = full(&data);
        let d = f.duration.expect(stem);
        let spf = first_frame(&data).0 as i64;
        for t in [d / 2, d / 4 * 3] {
            let m = landing(&data, &f, t, max, false, stem);
            eprintln!(
                "landing: {stem} target {t} -> e = {:?} samples",
                m.map(|m| m * spf)
            );
            if m.is_none() {
                missed.push(format!("{stem} target {t}"));
            }
        }
    }
    assert!(
        missed.is_empty(),
        "landed more than {max} frames away: {missed:?}"
    );
}

#[test]
fn toc_seeks_land_within_one_frame() {
    landings(
        &[
            "lame_vbr2_joint",
            "lame_v5_mono_22k",
            "id3v24_art_footer_vbr2_v1",
        ],
        1,
    );
}

#[test]
fn mean_bitrate_seeks_are_estimates() {
    landings(&["m1_vbr2_joint_noise", "m1_vbr5_mono_clicks"], 4);
}

#[test]
fn seek_clamps_and_ends() {
    let data = by_name("lame_cbr128_stereo");
    let f = full(&data);
    let d = f.duration.unwrap();
    assert!(f.exact);
    for t in [d, d + 10_000] {
        let mut o = Open::new(&data, 8192, false);
        assert_eq!(o.seek(t), Ok(()));
        assert_eq!(o.s.tell(), d, "seek {t}");
        assert_eq!(o.read(1152), Ok(vec![]), "seek {t}");
        assert_eq!(o.s.tell(), d, "seek {t} after read");
    }
    let mut o = Open::new(&data, 8192, false);
    assert_eq!(o.seek(d - 1), Ok(()));
    assert_eq!(o.read(1152).map(|v| v.len()), Ok(f.channels as usize));
    assert_eq!(o.read(1152), Ok(vec![]));
}

#[test]
fn seek_on_forward_only_is_unsupported() {
    let data = by_name("lame_cbr128_stereo");
    let f = stream_all(&data, 8192, Reads::Whole, true, 1152);
    let mut o = Open::new(&data, 8192, true);
    let mut got = Vec::new();
    for _ in 0..5 {
        got.extend(o.read(1152).unwrap());
    }
    assert_eq!(o.seek(0), Err(StreamError::Unsupported));
    assert_eq!(o.seek(40_000), Err(StreamError::Unsupported));
    got.extend(o.read_to_end(None));
    assert!(
        got == f.pcm,
        "reads after a refused seek differ from the unseeked run"
    );
}

#[test]
fn seek_on_closed_stream_is_arg() {
    let mut s = Box::<Stream>::default();
    let mut win = vec![0u8; 4096];
    let mut src = MemorySource::new(&[]);
    assert_eq!(s.seek(&mut win, &mut src, 0), Err(StreamError::Arg));
}

#[test]
fn seek_failure_is_sticky() {
    let data = by_name("lame_cbr128_stereo");
    let broken = Rc::new(Cell::new(false));
    let mut src = SeekSwitch {
        inner: MemorySource::new(&data),
        broken: broken.clone(),
    };
    let mut win = vec![0u8; 8192];
    let mut s = Box::<Stream>::default();
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    let mut pcm = vec![0i16; 2 * 1152];
    assert!(s.read(&mut win, &mut src, &mut pcm).unwrap() > 0);
    broken.set(true);
    assert_eq!(s.seek(&mut win, &mut src, 20_000), Err(StreamError::Decode));
    assert_eq!(
        s.read(&mut win, &mut src, &mut pcm),
        Err(StreamError::Decode)
    );
    assert_eq!(s.seek(&mut win, &mut src, 0), Err(StreamError::Decode));
    broken.set(false);
    assert_eq!(s.seek(&mut win, &mut src, 0), Err(StreamError::Decode));
}

#[test]
fn joined_file_seeks() {
    let one = by_name("lame_vbr2_joint");
    let data = [one.clone(), one].concat();
    let f = full(&data);
    assert_eq!(f.count(), 179_759);
    assert!(!f.exact);
    let mut o = Open::new(&data, 8192, false);
    o.read_to_end(Some(70_000));
    assert_eq!(o.seek(0), Ok(()));
    assert!(
        o.read_to_end(None) == f.pcm,
        "seek(0) did not replay the joined stream"
    );
    let m = landing(&data, &f, 100_000, 1, true, "joined");
    eprintln!(
        "joined landing: target 100000 -> e = {:?} samples",
        m.map(|m| m * 1152)
    );
    assert!(m.is_some(), "seek 100000 landed more than one frame away");
}

/// A deterministic xorshift64 generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn corpus() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    for dir in ["valid", "container", "malformed", "fuzz", "cve"] {
        let mut names: Vec<_> = std::fs::read_dir(fixtures().join(dir))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "mp3"))
            .collect();
        names.sort();
        v.extend(names.into_iter().map(|p| {
            (
                format!("{dir}/{}", p.file_name().unwrap().to_string_lossy()),
                p,
            )
        }));
    }
    v
}

/// Opens `data`, reads to the end (bounded) and, when seekable, seeks to 0, half the duration
/// and past the end, reading 10 calls after each. Panics are the failure; every result is
/// accepted.
fn damaged_run(data: &[u8], forward: bool, what: &str) {
    let mut win = vec![0u8; 4096];
    let mut src = source(data, Reads::Whole, forward);
    let mut s = Box::<Stream>::default();
    if s.open(&mut win, &mut src).is_err() {
        return;
    }
    let mut pcm = vec![0i16; 1152 * s.channels() as usize];
    let bound = data.len() + 64;
    let mut calls = 0;
    loop {
        calls += 1;
        assert!(calls < bound, "{what}: no end after {calls} reads");
        match s.read(&mut win, &mut src, &mut pcm) {
            Ok(0) | Err(_) => break,
            Ok(n) => assert!(n <= 1152, "{what}: read returned {n}"),
        }
    }
    if forward {
        return;
    }
    let d = s.duration().unwrap_or(data.len() as u64 * 8);
    for t in [0, d / 2, d.saturating_add(1_000_000)] {
        let r = s.seek(&mut win, &mut src, t);
        assert!(
            r.is_ok() || r == Err(StreamError::Decode),
            "{what}: seek {t} gave {r:?}"
        );
        for _ in 0..10 {
            if !matches!(s.read(&mut win, &mut src, &mut pcm), Ok(n) if n > 0) {
                break;
            }
        }
    }
}

#[test]
fn stream_damage_terminates() {
    for (name, path) in corpus() {
        let data = read(&path);
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15
            ^ name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
            }));
        let mut variants: Vec<(String, Vec<u8>)> = vec![("whole".into(), data.clone())];
        for i in 0..41 {
            variants.push((format!("cut {i}/40"), data[..data.len() * i / 40].to_vec()));
        }
        for i in 0..64 {
            let mut v = data.clone();
            for _ in 0..1 + rng.next() % 8 {
                let at = (rng.next() % v.len() as u64) as usize;
                v[at] = rng.next() as u8;
            }
            variants.push((format!("corrupt {i}"), v));
        }
        for (v, bytes) in &variants {
            for forward in [false, true] {
                damaged_run(bytes, forward, &format!("{name} {v} forward={forward}"));
            }
        }
    }
}

#[test]
fn garbage_xing_fields_are_safe() {
    let mut data = by_name("lame_vbr2_joint");
    let (_, tag) = first_frame(&data);
    assert!(tag.is_some_and(|x| x.vbr && x.has_toc && x.frames > 0));
    let id = data.windows(4).position(|w| w == b"Xing").expect("Xing");
    let flags = u32::from_be_bytes(data[id + 4..id + 8].try_into().unwrap());
    assert_eq!(flags & 7, 7, "F, B and TOC are all present");
    data[id + 8..id + 16].fill(0xFF);
    for i in 0..100 {
        data[id + 16 + i] = 255 - 2 * i as u8;
    }
    let lame = data.windows(4).position(|w| w == b"LAME").expect("LAME");
    data[lame + 21..lame + 24].fill(0xFF);
    let frames = frame_offsets(&data).len();
    let ceiling = frames * 1152;
    let d = {
        let mut o = Open::new(&data, 4096, false);
        let first = o.read_to_end(None);
        assert!(first.len() / o.s.channels() as usize <= ceiling);
        o.s.duration().expect("a duration")
    };
    let mut o = Open::new(&data, 4096, false);
    for t in [0, 1, 50_000, d / 2, u64::MAX] {
        assert_eq!(o.seek(t), Ok(()), "seek {t}");
        let got = o.read_to_end(None);
        assert!(
            got.len() / o.s.channels() as usize <= ceiling,
            "seek {t}: {} samples",
            got.len()
        );
    }
}

#[test]
fn nonmonotone_toc_seek_is_bounded() {
    // lame_vbr2_joint with F and B kept and only the table changed: [0, 200, 100 x 98].
    let mut data = by_name("lame_vbr2_joint");
    let id = data.windows(4).position(|w| w == b"Xing").expect("Xing");
    data[id + 16] = 0;
    data[id + 17] = 200;
    data[id + 18..id + 116].fill(100);
    let f = full(&data);
    let spf = 1152u64;
    let d = f.duration.unwrap();
    let ch = f.channels as usize;
    let bytes = Rc::new(Cell::new(0));
    let mut src = Counting {
        inner: MemorySource::new(&data),
        bytes: bytes.clone(),
    };
    let mut win = vec![0u8; 4096];
    let mut s = Box::<Stream>::default();
    assert_eq!(s.open(&mut win, &mut src), Ok(()));
    let before = bytes.get();
    let t = d / 2;
    assert_eq!(s.seek(&mut win, &mut src, t), Ok(()));
    // At most 21 frames are decoded or dropped, so about 21 frames of bytes plus two window
    // fills are read; the longest frame of this file is 1,000 bytes or less.
    let read = bytes.get() - before;
    let frames = frame_offsets(&data);
    let longest = frames
        .iter()
        .map(|(_, h)| h.frame_len as u64)
        .max()
        .unwrap();
    assert!(read <= 21 * longest + 2 * 4096, "seek read {read} bytes");
    let mut got = 0;
    let mut buf = vec![0i16; 1152 * ch];
    loop {
        match s.read(&mut win, &mut src, &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n as u64,
        }
    }
    assert!(
        got + t + 21 * spf >= f.count() as u64,
        "only {got} samples after seek {t}"
    );
}

#[test]
fn seek_into_long_zero_gap_continues() {
    let clean = by_name("m1_cbr128_stereo_tone");
    let at = frame_offsets(&clean)[29].0;
    let mut data = clean[..at].to_vec();
    data.extend(std::iter::repeat(0u8).take(80_000));
    data.extend_from_slice(&clean[at..]);
    let f = full(&data);
    assert_eq!(
        f.count(),
        full(&clean).count(),
        "zeros between frames change nothing"
    );
    let t = 47_682;
    let mut o = Open::new(&data, 8192, false);
    assert_eq!(o.seek(t), Ok(()));
    let got = o.read_to_end(None);
    let ch = f.channels as usize;
    // The CBR map knows nothing of the gap, so the numbering after the seek is not t's; but the
    // search crosses the gap and the output is the full decode's tail, from the frames after it
    // (the first two, starved by the reset, are dropped).
    assert!(
        got.len() / ch + 31 * 1152 >= f.count(),
        "only {} samples after the seek",
        got.len() / ch
    );
    // The filter bank starts from silence, so the first frame or two may differ.
    let tail = &f.pcm[f.pcm.len() - got.len()..];
    let settled = 2 * 1152 * ch;
    assert!(
        got[settled..] == tail[settled..],
        "output after the seek is not the full output's tail"
    );
}

/// R25: frames starved by a seek's decoder reset are not damaged, so they are not counted: the seek
/// into a VBR file that lands past the reservoir gives `skipped_frames` 0, as the full decode does.
#[test]
fn seek_does_not_count_frames_starved_by_the_reset() {
    let data = by_name("m1_vbr5_mono_clicks");
    let whole = full(&data);
    assert_eq!(whole.skipped, 0);
    let mut o = Open::new(&data, 8192, false);
    assert_eq!(o.seek(12000), Ok(()));
    let tail = o.read_to_end(None);
    assert!(!tail.is_empty());
    assert_eq!(o.s.skipped_frames(), 0);
}
