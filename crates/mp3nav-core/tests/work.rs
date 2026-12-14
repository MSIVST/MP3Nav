//! The per-call work invariants (SPEC 7, "Bounded work"; `docs/bounded-work.md`): every `open`,
//! `read`, `seek` and `decode_frame` call examines at most 3B + 64C bytes in its search loops and
//! moves at most A·B + W(F + 2) bytes in window compaction. Needs the `work` feature.
mod common;

use common::junk::{self, SHORT};
use common::*;
use mp3nav_core::decoder::{DecodeError, Decoder};
use mp3nav_core::stream::Stream;
use mp3nav_core::work::Work;

/// What `stream_calls` saw over all its calls.
#[derive(Default)]
struct Totals {
    calls: usize,
    cands: u64,
    frames: u64,
    scan: u64,
    bytes: u64,
}

/// Opens `data` through a `window`-byte window and reads it to the end, then seeks to each of
/// `seeks` and reads 4 times; `each(call, work)` runs after every call.
fn stream_calls(
    data: &[u8],
    window: usize,
    reads: Reads,
    seeks: &[u64],
    mut each: impl FnMut(&str, Work),
) -> Totals {
    let mut t = Totals::default();
    let tally = |t: &mut Totals, w: Work| {
        t.calls += 1;
        t.cands += w.cands;
        t.frames += w.frames;
        t.scan += w.scan;
        t.bytes += w.bytes;
    };
    let mut win = vec![0u8; window];
    let mut src = source(data, reads, false);
    let mut s = Box::new(Stream::default());
    let open = s.open(&mut win, &mut src);
    each("open", s.work());
    tally(&mut t, s.work());
    if open.is_err() {
        return t;
    }
    let mut pcm = vec![0i16; 2 * 1152];
    for i in 1..=(data.len() + 16) * 4 {
        let r = s.read(&mut win, &mut src, &mut pcm);
        each(&format!("read {i}"), s.work());
        tally(&mut t, s.work());
        if matches!(r, Ok(0) | Err(_)) {
            break;
        }
    }
    for &target in seeks {
        let r = s.seek(&mut win, &mut src, target);
        each(&format!("seek {target}"), s.work());
        tally(&mut t, s.work());
        if r.is_err() {
            break;
        }
        for i in 1..=4 {
            let _ = s.read(&mut win, &mut src, &mut pcm);
            each(&format!("seek {target} read {i}"), s.work());
            tally(&mut t, s.work());
        }
    }
    t
}

/// Plan 3 remembered one scanned zero run; `alt` (look-aheads alternating between a long run and
/// short ones) and `desc` (look-aheads moving backwards through one run) defeated it (ruling
/// R24). The run table keeps the zero-run scan to each byte once plus < 64 per candidate.
#[test]
fn zero_run_scan_is_linear_on_crafted_layouts() {
    for (name, unit, data) in [
        ("alt", junk::alt_unit(), junk::alt(SHORT)),
        ("desc", junk::desc_unit(), junk::desc(SHORT)),
    ] {
        for window in [Stream::MIN_WINDOW, 8192] {
            let t = stream_calls(&data, window, Reads::Whole, &[], |call, w| {
                assert!(
                    w.scan <= 3 * w.bytes + 64 * w.cands,
                    "{name} w{window} {call}: {w:?}"
                );
                assert_eq!(w.check(window), Ok(()), "{name} w{window} {call}: {w:?}");
            });
            println!(
                "{name} w{window}: {} calls, {} bytes, scan {}, {} candidates, {} frames",
                t.calls, t.bytes, t.scan, t.cands, t.frames
            );
            // The counters count: the whole input passes the search, and every unit of junk
            // gives at least one rejected candidate or dropped frame (at the 4,096-byte window,
            // `alt`'s zeros run past the window's end, so its long headers are confirmed, R9,
            // and dropped as incompatible).
            assert!(
                t.bytes >= data.len() as u64,
                "{name} w{window}: {} bytes",
                t.bytes
            );
            assert!(
                t.scan >= data.len() as u64,
                "{name} w{window}: scan {}",
                t.scan
            );
            let units = SHORT / unit.len() + 1;
            assert!(
                t.cands + t.frames >= units as u64,
                "{name} w{window}: {} candidates",
                t.cands
            );
        }
    }
}

/// Every fixture through both APIs: each call meets both invariants.
#[test]
fn every_fixture_call_meets_the_invariants() {
    let mut damaged = Vec::new();
    for dir in ["malformed", "fuzz", "cve"] {
        let mut v: Vec<_> = std::fs::read_dir(fixtures().join(dir))
            .unwrap_or_else(|e| panic!("fixtures/{dir} readable: {e}"))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "mp3"))
            .collect();
        v.sort();
        damaged.extend(v.into_iter().map(|p| {
            (
                format!("{dir}/{}", p.file_name().unwrap().to_string_lossy()),
                p,
            )
        }));
    }
    let streams = stream_fixtures();
    assert_eq!(
        (streams.len(), damaged.len()),
        (25, 29),
        "stream fixtures (valid, container, stream; damaged)"
    );
    let mut calls = 0;
    for (name, path) in streams.iter().chain(&damaged) {
        let data = read(path);
        for window in [4096, 8192] {
            for reads in [Reads::Whole, Reads::One] {
                let t = stream_calls(
                    &data,
                    window,
                    reads,
                    &[1000, 30000, 4_000_000_000],
                    |call, w| {
                        assert_eq!(
                            w.check(window),
                            Ok(()),
                            "{name} w{window} {reads:?} {call}: {w:?}"
                        );
                    },
                );
                calls += t.calls;
            }
        }
    }
    println!(
        "stream: {} files, {calls} calls",
        streams.len() + damaged.len()
    );

    let mut frames = Vec::new();
    for dir in [
        "valid",
        "container",
        "stream",
        "malformed",
        "fuzz",
        "cve",
        "is_topband",
    ] {
        let mut v: Vec<_> = std::fs::read_dir(fixtures().join(dir))
            .unwrap_or_else(|e| panic!("fixtures/{dir} readable: {e}"))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "mp3"))
            .collect();
        v.sort();
        frames.extend(v);
    }
    assert_eq!(frames.len(), 68, "frame API fixtures");
    let mut calls = 0;
    let mut pcm = vec![0i16; 2 * 1152];
    for path in &frames {
        let data = read(path);
        let mut dec = Box::new(Decoder::new());
        let mut pos = 0;
        while pos < data.len() {
            let d = dec.decode_frame(&data[pos..], &mut pcm);
            let w = dec.work();
            calls += 1;
            assert_eq!(w.check(0), Ok(()), "{} at {pos}: {w:?}", path.display());
            assert_eq!(w.bytes, (data.len() - pos) as u64);
            assert_eq!(w.frames, u64::from(d.result != Err(DecodeError::Truncated)));
            if d.result == Err(DecodeError::Truncated) {
                break;
            }
            pos += d.used;
        }
    }
    println!("frame: {} files, {calls} calls", frames.len());
}

/// `FF E3 10` repeated (a valid MPEG-2.5 header every third byte, never followed by another, the
/// `d1` kind of `make_junk.py`): `n` bytes of it.
fn dense(n: usize) -> Vec<u8> {
    [0xFF, 0xE3, 0x10].iter().copied().cycle().take(n).collect()
}

/// An APEv2 tag of `items` bytes of items and its 32-byte footer (SPEC 6.1 Open step 2).
fn ape(items: usize) -> Vec<u8> {
    let mut t = vec![0x41; items];
    t.extend_from_slice(b"APETAGEX");
    for v in [2000u32, (items + 32) as u32, 1, 0, 0, 0] {
        t.extend_from_slice(&v.to_le_bytes());
    }
    t
}

/// Header-dense junk in the last 2,048 bytes of the audio: at the end of the input, and before a
/// trailing tag much longer than the window. Nothing more can enter the window's view there, so
/// compacting it again for every candidate would be work for nothing.
#[test]
fn compaction_is_bounded_at_the_end_of_the_input() {
    let tone = read(fixtures().join("valid").join("m1_cbr128_stereo_tone.mp3"));
    let mut at_end = tone.clone();
    at_end.extend(dense(1800));
    let mut before_tag = at_end.clone();
    before_tag.extend(ape(100_000));
    for (name, data) in [("end", &at_end), ("tag", &before_tag)] {
        for window in [Stream::MIN_WINDOW, 8192] {
            for reads in [Reads::Whole, Reads::One] {
                let t = stream_calls(data, window, reads, &[1000], |call, w| {
                    assert_eq!(
                        w.check(window),
                        Ok(()),
                        "{name} w{window} {reads:?} {call}: {w:?}"
                    );
                });
                assert!(
                    t.cands >= 500,
                    "{name} w{window} {reads:?}: {} candidates",
                    t.cands
                );
            }
        }
    }
}
