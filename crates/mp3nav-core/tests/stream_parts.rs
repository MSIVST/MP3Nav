mod common;

use common::*;
use mp3nav_core::header::{Header, Layer, compatible, find_frame, parse_header};
use mp3nav_core::stream::source::{MemorySource, Source};
use mp3nav_core::stream::tags::{id3v2_len, trailing_tags_len};
use mp3nav_core::stream::window::Window;
use mp3nav_core::stream::xing::{Xing, parse};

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
    assert_eq!(
        drain(&mut Ragged::new(MemorySource::new(&data)), &data),
        data
    );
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
fn window_limit_zero_ends_at_once() {
    // set_limit(Some(0)) is the limit at offset 0, not "no limit" (plan 4, task 4).
    let data = pseudo_random(1000);
    let mut src = MemorySource::new(&data);
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(0);
    w.set_limit(Some(0));
    w.fill(&mut buf, &mut src);
    assert!(w.data(&buf).is_empty());
    assert!(w.at_end());
    assert_eq!(w.pos(), 0);
    // Removing the limit lets the same bytes in.
    w.set_limit(None);
    w.fill(&mut buf, &mut src);
    assert_eq!(w.data(&buf), &data[..]);
}

#[test]
fn window_skip_by_seek_and_by_read() {
    let data = pseudo_random(20_000);
    for mode in 0..3 {
        // 0: seekable (skip by seek), 1: forward-only, 2: length known but seek always fails
        // (FailingSeek: skip falls back to reading and discarding).
        let mut buf = [0u8; 4096];
        let mut w = Window::default();
        w.reset_at(0);
        let mut mem = MemorySource::new(&data);
        let mut fwd = ForwardOnly(MemorySource::new(&data));
        let mut fail = FailingSeek(MemorySource::new(&data));
        let src: &mut dyn Source = match mode {
            0 => &mut mem,
            1 => &mut fwd,
            _ => &mut fail,
        };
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
    // A footer claiming a size below the footer's own 32 bytes is not a tag (plan 4, task 4).
    assert_eq!(trailing_tags_len(&pad(ape(16, 0)), 10_000), 0);
    assert_eq!(trailing_tags_len(&pad(ape(31, 0)), 10_000), 0);
    let mut small_both = ape(16, 0);
    small_both.extend(id3v1());
    assert_eq!(trailing_tags_len(&pad(small_both), 10_000), 128);
    assert_eq!(trailing_tags_len(&pad(ape(100, 0x8000_0000)), 10_000), 132);
    let mut both = ape(100, 0);
    both.extend(id3v1());
    assert_eq!(trailing_tags_len(&pad(both), 10_000), 228);
    // An APEv2 header (flag bit 31) plus an ID3v1 tag: 32 + 100 + 128.
    let mut both_header = ape(100, 0x8000_0000);
    both_header.extend(id3v1());
    assert_eq!(trailing_tags_len(&pad(both_header), 10_000), 260);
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
        (
            "container",
            "lame_cbr128_stereo",
            false,
            78,
            33_017,
            576,
            1_080,
        ),
        ("container", "lame_vbr2_joint", true, 78, 27_902, 576, 1_080),
        ("container", "lame_v5_mono_22k", true, 79, 7_231, 576, 828),
        ("stream", "lame_cbr128_crc", false, 40, 17_135, 576, 1_404),
    ];
    for (dir, name, vbr, f, b, d, p) in cases {
        let (frame, h) = first_frame(&fixture(dir, name));
        let x = parse(&frame, &h).unwrap_or_else(|| panic!("{name}: no tag"));
        assert_eq!(
            (x.vbr, x.frames, x.bytes, x.delay, x.padding),
            (vbr, f, b, d, p),
            "{name}"
        );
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
    // Cut inside the LAME block (after the TOC and quality): the extension is absent, the
    // Xing fields before it still parse (plan 4, task 4).
    let ext = frame
        .windows(4)
        .position(|w| w == b"LAME")
        .expect("LAME in the fixture");
    let x = parse(&frame[..ext + 10], &h).unwrap();
    assert!(x.has_toc && !x.lame, "{x:?}");
    assert_eq!((x.frames, x.bytes, x.delay, x.padding), (78, 33_017, 0, 0));
    // Cut inside the quality word (after the TOC): same, with the TOC present.
    let x = parse(&frame[..at + 16 + 100 + 2], &h).unwrap();
    assert!(x.has_toc && !x.lame, "{x:?}");
}

#[test]
fn xing_plain_offset_is_checked_before_crc_offset() {
    // A protected frame holding a Xing tag at both offsets parses the plain one (plan 4,
    // task 4): the plain tag here claims 999 frames, the CRC-offset one the real 78.
    let (frame, h) = first_frame(&fixture("container", "lame_cbr128_stereo"));
    let plain = parse(&frame, &h).unwrap();
    let mut both = frame[..4].to_vec();
    both.extend_from_slice(&[0xAB, 0xCD]);
    both.extend_from_slice(&frame[4..frame.len() - 2]);
    both[1] &= 0xFE;
    let h2 = parse_header([both[0], both[1], both[2], both[3]]).unwrap();
    assert!(h2.protected);
    assert_eq!(parse(&both, &h2), Some(plain)); // only the CRC offset: the real tag
    let at = 4 + h2.side_info_len();
    both[at..at + 4].copy_from_slice(b"Xing");
    both[at + 4..at + 8].copy_from_slice(&1u32.to_be_bytes());
    both[at + 8..at + 12].copy_from_slice(&999u32.to_be_bytes());
    assert_eq!(parse(&both, &h2).unwrap().frames, 999);
}

#[test]
fn xing_encoder_ids() {
    let (frame, h) = first_frame(&fixture("container", "lame_cbr128_stereo"));
    let ext = frame
        .windows(4)
        .position(|w| w == b"LAME")
        .expect("LAME in the fixture");
    assert!(ext > 4 + h.side_info_len() + 16 + 100);
    for (id, lame) in [(b"Lavf", true), (b"Lavc", true), (b"XXXX", false)] {
        let mut f = frame.clone();
        f[ext..ext + 4].copy_from_slice(id);
        let x = parse(&f, &h).unwrap();
        assert_eq!(x.lame, lame);
        assert_eq!(x.delay, if lame { 576 } else { 0 });
    }
}

/// `frame` with a Fraunhofer VBRI tag at byte 36: version 1, delay 2,257, quality 75, then the
/// byte count `bytes` and the frame count `frames` (both count the tag frame), as in the
/// HydrogenAudio pack's `13_extended-vbri_fraunhofer_layout.mp3`.
fn with_vbri(frame: &[u8], bytes: u32, frames: u32) -> Vec<u8> {
    let mut f = frame.to_vec();
    f[36..40].copy_from_slice(b"VBRI");
    f[40..46].copy_from_slice(&[0, 1, 0x08, 0xD1, 0, 75]);
    f[46..50].copy_from_slice(&bytes.to_be_bytes());
    f[50..54].copy_from_slice(&frames.to_be_bytes());
    f
}

#[test]
fn vbri_fields() {
    let (frame, h) = first_frame(&fixture("container", "lame_t_cbr160"));
    assert_eq!(parse(&frame, &h), None);
    let v = with_vbri(&frame, 134_346, 232);
    // F counts the audio frames only, as Xing's F does: 232 - 1.
    let x = parse(&v, &h).expect("a VBRI tag");
    assert_eq!(
        (
            x.vbr, x.frames, x.bytes, x.has_toc, x.lame, x.delay, x.padding
        ),
        (true, 231, 134_346, false, false, 0, 0)
    );
    // A frame count of 0 is absent.
    assert_eq!(parse(&with_vbri(&frame, 134_346, 0), &h).unwrap().frames, 0);
    // A field cut off by the frame end is absent; the frame is still the tag frame.
    let x = parse(&v[..36 + 16], &h).expect("a VBRI tag");
    assert_eq!((x.frames, x.bytes), (0, 134_346));
    // Only Layer III carries the tag.
    let mut l2 = v.clone();
    l2[1] = (l2[1] & !0x06) | 0x04;
    let h2 = parse_header([l2[0], l2[1], l2[2], l2[3]]).unwrap();
    assert_eq!(h2.layer, Layer::II);
    assert_eq!(parse(&l2, &h2), None);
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

/// A source at a 4 GiB-plus base offset: `len`/`seek` are in absolute coordinates.
struct Based<'a> {
    data: &'a [u8],
    base: u64,
    pos: u64,
}

impl Source for Based<'_> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let at = usize::try_from(self.pos.saturating_sub(self.base)).unwrap_or(usize::MAX);
        let rest = self.data.get(at..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        if let (Some(d), Some(s)) = (buf.get_mut(..n), rest.get(..n)) {
            d.copy_from_slice(s);
        }
        self.pos += n as u64;
        n
    }

    fn len(&self) -> Option<u64> {
        Some(self.base + self.data.len() as u64)
    }

    fn seek(&mut self, pos: u64) -> bool {
        if (self.base..=self.base + self.data.len() as u64).contains(&pos) {
            self.pos = pos;
            true
        } else {
            false
        }
    }
}

#[test]
fn window_offsets_past_4_gib() {
    // Offsets are u64 while start/end are u32: crossing 2^32 in compaction and skip must not
    // wrap (plan 4, task 4).
    let data = pseudo_random(20_000);
    let base = (1u64 << 32) - 100;
    let mut src = Based {
        data: &data,
        base,
        pos: base,
    };
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(base);
    w.fill(&mut buf, &mut src);
    assert_eq!(&w.data(&buf)[..100], &data[..100]);
    assert_eq!(w.pos(), base);
    w.consume(4096);
    assert_eq!(w.pos(), base + 4096);
    w.fill(&mut buf, &mut src);
    assert_eq!(&w.data(&buf)[..100], &data[4096..4196]);
    assert_eq!(w.pos(), base + 4096);
    assert!(w.skip(5000, &mut buf, &mut src));
    assert_eq!(w.pos(), base + 4096 + 5000);
    w.fill(&mut buf, &mut src);
    assert_eq!(&w.data(&buf)[..100], &data[9096..9196]);
    assert!(!w.skip(100_000, &mut buf, &mut src));
    assert!(w.pos() <= base + data.len() as u64);
}

#[test]
fn seek_past_end_source_ends_cleanly() {
    // A seekable source that accepts seeks past the end: skip lands there and the window is
    // simply at its end (plan 4, task 4).
    let data = pseudo_random(5000);
    let mut src = SeekPastEnd {
        data: &data,
        pos: 0,
    };
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(0);
    w.fill(&mut buf, &mut src);
    assert!(w.skip(100_000, &mut buf, &mut src));
    assert_eq!(w.pos(), 100_000);
    w.fill(&mut buf, &mut src);
    assert!(w.data(&buf).is_empty());
    assert!(w.at_end());
}

#[test]
fn window_skip_overflow_fails_cleanly() {
    let data = pseudo_random(5_000);
    let mut src = MemorySource::new(&data);
    let mut buf = [0u8; 4096];
    let mut w = Window::default();
    w.reset_at(100);
    assert!(!w.skip(u64::MAX - 10, &mut buf, &mut src));
    assert!(
        w.pos() >= 100 && w.pos() <= 100 + data.len() as u64,
        "pos {}",
        w.pos()
    );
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
