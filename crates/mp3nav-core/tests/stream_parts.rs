mod common;

use common::*;
use mp3nav_core::header::{compatible, find_frame, parse_header, Header};
use mp3nav_core::stream::source::{MemorySource, Source};
use mp3nav_core::stream::tags::{id3v2_len, trailing_tags_len};
use mp3nav_core::stream::window::Window;
use mp3nav_core::stream::xing::{parse, Xing};

fn pseudo_random(n: usize) -> Vec<u8> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

#[test]
fn memory_source_reads_and_seeks() {
    let data: Vec<u8> = (0..10).collect();
    let mut s = MemorySource::new(&data);
    let mut b = [0u8; 4];
    assert_eq!(s.read(&mut b), 4);
    assert_eq!(b, [0, 1, 2, 3]);
    assert_eq!(s.len(), Some(10));
    assert!(s.seek(8));
    assert_eq!(s.read(&mut b), 2);
    assert_eq!(&b[..2], &[8, 9]);
    assert_eq!(s.read(&mut b), 0);
    assert!(!s.seek(11));
}

fn drain(src: &mut dyn Source, data: &[u8]) -> Vec<u8> {
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(0);
    let mut out = Vec::new();
    let cycle = [1usize, 417, 4096, 13];
    let mut i = 0;
    loop {
        if w.data(&buf).len() < 4096 && !w.at_end() {
            w.fill(&mut buf, src);
        }
        let avail = w.data(&buf).len();
        if avail == 0 {
            assert!(w.at_end());
            break;
        }
        let n = cycle[i % cycle.len()].min(avail);
        i += 1;
        assert_eq!(w.pos(), out.len() as u64);
        out.extend_from_slice(&w.data(&buf)[..n]);
        w.consume(n);
    }
    assert_eq!(out.len(), data.len());
    out
}

#[test]
fn window_delivers_the_same_bytes_for_any_split() {
    let data = pseudo_random(20_000);
    assert_eq!(drain(&mut OneByte(MemorySource::new(&data)), &data), data);
    assert_eq!(drain(&mut Ragged::new(MemorySource::new(&data)), &data), data);
    assert_eq!(drain(&mut MemorySource::new(&data), &data), data);
}

#[test]
fn window_limit_caps_data() {
    let data = pseudo_random(1000);
    let mut src = MemorySource::new(&data);
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(0);
    w.set_limit(Some(100));
    w.fill(&mut buf, &mut src);
    assert_eq!(w.data(&buf), &data[..100]);
    assert!(!w.at_end());
    w.consume(60);
    assert_eq!(w.data(&buf), &data[60..100]);
    w.consume(40);
    assert!(w.data(&buf).is_empty());
    assert!(w.at_end());
    assert_eq!(w.pos(), 100);
}

#[test]
fn window_skip_by_seek_and_by_read() {
    let data = pseudo_random(20_000);
    for forward_only in [false, true] {
        let mut buf = [0u8; 4096];
        let mut w = Window::default();
        w.reset_at(0);
        let mut mem = MemorySource::new(&data);
        let mut fwd = ForwardOnly(MemorySource::new(&data));
        let src: &mut dyn Source = if forward_only { &mut fwd } else { &mut mem };
        w.fill(&mut buf, src);
        w.consume(10);
        assert!(w.skip(4_990, &mut buf, src));
        assert_eq!(w.pos(), 5_000);
        w.fill(&mut buf, src);
        assert_eq!(&w.data(&buf)[..100], &data[5_000..5_100]);
        // Past the end: false.
        assert!(!w.skip(100_000, &mut buf, src));
    }
}

#[test]
fn id3v2_len_values() {
    let tag = |v: u8, flags: u8, size: [u8; 4]| {
        let mut b = b"ID3".to_vec();
        b.extend_from_slice(&[v, 0, flags]);
        b.extend_from_slice(&size);
        b
    };
    assert_eq!(id3v2_len(&tag(4, 0, [0, 0, 2, 1])), Some(267));
    assert_eq!(id3v2_len(&tag(4, 0x10, [0, 0, 2, 1])), Some(277));
    for v in [2, 3, 4] {
        assert!(id3v2_len(&tag(v, 0, [0, 0, 0, 0])).is_some());
    }
    assert_eq!(id3v2_len(&tag(5, 0, [0, 0, 2, 1])), None);
    assert_eq!(id3v2_len(&tag(0xFF, 0, [0, 0, 2, 1])), None);
    assert_eq!(id3v2_len(&tag(4, 0, [0, 0, 0x80, 1])), None);
    let mut bad = tag(4, 0, [0, 0, 2, 1]);
    bad[2] = b'2';
    assert_eq!(id3v2_len(&bad), None);
    assert_eq!(id3v2_len(&bad[..9]), None);
}

#[test]
fn trailing_tags_len_values() {
    let id3v1 = || {
        let mut t = vec![0u8; 128];
        t[..3].copy_from_slice(b"TAG");
        t
    };
    let ape = |size: u32, flags: u32| {
        let mut f = vec![0u8; 32];
        f[..8].copy_from_slice(b"APETAGEX");
        f[12..16].copy_from_slice(&size.to_le_bytes());
        f[20..24].copy_from_slice(&flags.to_le_bytes());
        f
    };
    let pad = |v: Vec<u8>| {
        let mut t = vec![0x55u8; 160 - v.len()];
        t.extend(v);
        t
    };
    assert_eq!(trailing_tags_len(&pad(id3v1()), 10_000), 128);
    assert_eq!(trailing_tags_len(&pad(ape(100, 0)), 10_000), 100);
    assert_eq!(trailing_tags_len(&pad(ape(100, 0x8000_0000)), 10_000), 132);
    let mut both = ape(100, 0);
    both.extend(id3v1());
    assert_eq!(trailing_tags_len(&pad(both), 10_000), 228);
    assert_eq!(trailing_tags_len(&[0x55u8; 160], 10_000), 0);
    assert_eq!(trailing_tags_len(&pad(ape(100_000, 0)), 500), 500);
    // A file shorter than 160 bytes: the tail is the whole file.
    assert_eq!(trailing_tags_len(&id3v1(), 128), 128);
}

fn first_frame(data: &[u8]) -> (Vec<u8>, Header) {
    let start = id3v2_len(data).unwrap_or(0) as usize;
    let (off, h) = find_frame(&data[start..]).expect("a frame");
    let at = start + off;
    (data[at..at + h.frame_len].to_vec(), h)
}

fn fixture(dir: &str, name: &str) -> Vec<u8> {
    read(fixtures().join(dir).join(format!("{name}.mp3")))
}

#[test]
fn xing_fields_of_fixtures() {
    let cases = [
        ("container", "lame_cbr128_stereo", false, 78, 33_017, 576, 1_080),
        ("container", "lame_vbr2_joint", true, 78, 27_902, 576, 1_080),
        ("container", "lame_v5_mono_22k", true, 79, 7_231, 576, 828),
        ("stream", "lame_cbr128_crc", false, 40, 17_135, 576, 1_404),
    ];
    for (dir, name, vbr, f, b, d, p) in cases {
        let (frame, h) = first_frame(&fixture(dir, name));
        let x = parse(&frame, &h).unwrap_or_else(|| panic!("{name}: no tag"));
        assert_eq!((x.vbr, x.frames, x.bytes, x.delay, x.padding), (vbr, f, b, d, p), "{name}");
        assert!(x.has_toc && x.lame, "{name}");
        assert!(x.toc.iter().any(|&t| t != 0), "{name}");
    }
    let (frame, h) = first_frame(&fixture("container", "lame_t_cbr160"));
    assert_eq!(parse(&frame, &h), None);
}

#[test]
fn xing_at_crc_offset() {
    let (frame, h) = first_frame(&fixture("container", "lame_cbr128_stereo"));
    let plain = parse(&frame, &h).unwrap();
    let mut shifted = frame[..4].to_vec();
    shifted.extend_from_slice(&[0xAB, 0xCD]);
    shifted.extend_from_slice(&frame[4..frame.len() - 2]);
    shifted[1] &= 0xFE;
    let h2 = parse_header([shifted[0], shifted[1], shifted[2], shifted[3]]).unwrap();
    assert!(h2.protected);
    assert_eq!(parse(&shifted, &h2), Some(plain));
}

#[test]
fn xing_fields_outside_frame_are_absent() {
    let (frame, h) = first_frame(&fixture("container", "lame_cbr128_stereo"));
    let at = 4 + h.side_info_len();
    // Cut inside the TOC: id(4) flags(4) F(4) B(4) then the TOC.
    let cut = &frame[..at + 16 + 50];
    let x = parse(cut, &h).unwrap();
    assert!(!x.has_toc && !x.lame);
    assert_eq!((x.frames, x.bytes), (78, 33_017));
    assert_eq!((x.delay, x.padding), (0, 0));
    // Cut inside B: F parses, B is absent.
    let x = parse(&frame[..at + 14], &h).unwrap();
    assert_eq!((x.frames, x.bytes), (78, 0));
    // F = 0 is absent.
    let mut z = frame.clone();
    z[at + 8..at + 12].copy_from_slice(&[0; 4]);
    assert_eq!(parse(&z, &h).unwrap().frames, 0);
}

#[test]
fn xing_encoder_ids() {
    let (frame, h) = first_frame(&fixture("container", "lame_cbr128_stereo"));
    let ext = frame.windows(4).position(|w| w == b"LAME").expect("LAME in the fixture");
    assert!(ext > 4 + h.side_info_len() + 16 + 100);
    for (id, lame) in [(b"Lavf", true), (b"Lavc", true), (b"XXXX", false)] {
        let mut f = frame.clone();
        f[ext..ext + 4].copy_from_slice(id);
        let x = parse(&f, &h).unwrap();
        assert_eq!(x.lame, lame);
        assert_eq!(x.delay, if lame { 576 } else { 0 });
    }
}

#[test]
fn compatible_headers() {
    let (_, a) = first_frame(&fixture("container", "lame_cbr128_stereo"));
    assert!(compatible(&a, &a));
    let mut b = a;
    b.bitrate = 192_000;
    b.padding = !a.padding;
    b.mode = mp3nav_core::header::Mode::JointStereo;
    assert!(compatible(&a, &b));
    let mut c = a;
    c.sample_rate = 48_000;
    assert!(!compatible(&a, &c));
    let mut c = a;
    c.version = mp3nav_core::header::Version::Mpeg2;
    assert!(!compatible(&a, &c));
    let mut c = a;
    c.layer = mp3nav_core::header::Layer::II;
    assert!(!compatible(&a, &c));
    let mut c = a;
    c.mode = mp3nav_core::header::Mode::Mono;
    assert!(!compatible(&a, &c));
}

#[test]
fn window_skip_overflow_fails_cleanly() {
    let data = pseudo_random(5_000);
    let mut src = MemorySource::new(&data);
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(100);
    assert!(!w.skip(u64::MAX - 10, &mut buf, &mut src));
    assert!(w.pos() >= 100 && w.pos() <= 100 + data.len() as u64, "pos {}", w.pos());
}

#[test]
fn zero_state_equals_default() {
    // Stream holds Xing and Window all-zero, so Default must be that exact state.
    // SAFETY (test only): both are plain integers and bools, for which zero is valid.
    let (xz, wz): (Xing, Window) = unsafe { (core::mem::zeroed(), core::mem::zeroed()) };
    let xd = Xing::default();
    assert_eq!(xz, xd);
    assert_eq!(xd.toc, [0u8; 100]);
    // Window has no PartialEq; compare through Debug (padding bytes are not meaningful).
    assert_eq!(format!("{:?}", Window::default()), format!("{wz:?}"));
}
