//! Integration tests for MP3Nav extensions:
//! 1. Frame API CRC visibility (`Decoder::last_crc`)
//! 2. De-emphasis (`50/15 us` and `CCITT J.17`, `Auto` / `Off` / `Force5015` / `ForceJ17`)
//! 3. Apple `iTunSMPB` gapless tags (ID3v2.2 / v2.3 / v2.4, encodings, LAME precedence)
//! 4. Mid-stream reservoir underflow handling (muted initial starved frames, zero lost frames)
//! 5. Optional Packet-Loss Concealment (`Stream::set_plc`)
//! 6. Opt-in caller-allocated VBR frame index (`Stream::build_index` / `Stream::seek_indexed`)

use std::path::PathBuf;

use mp3nav_core::decoder::{DecodeError, Decoder};
use mp3nav_core::deemphasis::DeemphasisMode;
use mp3nav_core::header::{find_frame, parse_header};
use mp3nav_core::stream::source::{MemorySource, Source};
use mp3nav_core::stream::tags::{ItunSmpb, parse_itunsmpb_comm};
use mp3nav_core::stream::{SeekEntry, Stream, StreamError};

fn fixture(rel: &str) -> Vec<u8> {
    let dir = std::env::var_os("MP3NAV_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../libmad-arm1176-starter/tests/fixtures")
        });
    std::fs::read(dir.join(rel)).expect("fixture")
}

struct CustomSrc<'a> {
    data: &'a [u8],
    pos: usize,
    chunk: usize,
    seekable: bool,
}

impl<'a> CustomSrc<'a> {
    fn new(data: &'a [u8], chunk: usize, seekable: bool) -> Self {
        Self {
            data,
            pos: 0,
            chunk,
            seekable,
        }
    }
}

impl Source for CustomSrc<'_> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let rest = &self.data[self.pos..];
        let n = buf.len().min(self.chunk).min(rest.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.pos += n;
        n
    }

    fn len(&self) -> Option<u64> {
        self.seekable.then_some(self.data.len() as u64)
    }

    fn seek(&mut self, pos: u64) -> bool {
        if !self.seekable {
            return false;
        }
        match usize::try_from(pos) {
            Ok(p) if p <= self.data.len() => {
                self.pos = p;
                true
            }
            _ => false,
        }
    }
}

fn decode_stream_all(
    data: &[u8],
    window: usize,
    chunk: usize,
    seekable: bool,
    configure: impl FnOnce(&mut Stream),
) -> (Box<Stream>, Vec<i16>) {
    let mut st = Box::new(Stream::default());
    let mut win = vec![0u8; window];
    let mut src = CustomSrc::new(data, chunk, seekable);
    st.open(&mut win, &mut src).expect("open");
    configure(&mut st);
    let ch = usize::from(st.channels());
    let mut out = Vec::new();
    let mut buf = vec![0i16; 1152 * ch];
    loop {
        let n = st.read(&mut win, &mut src, &mut buf).expect("read");
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n * ch]);
    }
    (st, out)
}

fn synchsafe32(v: u32) -> [u8; 4] {
    [
        ((v >> 21) & 0x7F) as u8,
        ((v >> 14) & 0x7F) as u8,
        ((v >> 7) & 0x7F) as u8,
        (v & 0x7F) as u8,
    ]
}

fn build_id3v23_itunsmpb(delay: u32, padding: u32, length: u64, with_large_apic: bool) -> Vec<u8> {
    let mut body = Vec::new();
    if with_large_apic {
        // 12 KB dummy APIC frame before COMM to exercise Window::skip across multiple windows.
        let apic = vec![0x42u8; 12_000];
        body.extend_from_slice(b"APIC");
        body.extend_from_slice(&(apic.len() as u32).to_be_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&apic);
    }
    let val = format!(
        " 00000000 {delay:08X} {padding:08X} {length:016X} 00000000 00000000 00000000 00000000"
    );
    let mut comm = vec![0u8]; // ISO-8859-1
    comm.extend_from_slice(b"eng");
    comm.extend_from_slice(b"iTunSMPB\0");
    comm.extend_from_slice(val.as_bytes());
    body.extend_from_slice(b"COMM");
    body.extend_from_slice(&(comm.len() as u32).to_be_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend_from_slice(&comm);
    body.extend_from_slice(&[0u8; 32]); // trailing ID3v2 padding

    let mut tag = Vec::new();
    tag.extend_from_slice(b"ID3");
    tag.extend_from_slice(&[3, 0, 0]); // v2.3.0, flags=0
    tag.extend_from_slice(&synchsafe32(body.len() as u32));
    tag.extend_from_slice(&body);
    tag
}

fn build_id3v24_itunsmpb_dli(delay: u32, padding: u32, length: u64) -> Vec<u8> {
    let val = format!(" 00000000 {delay:08X} {padding:08X} {length:016X}");
    let mut comm = Vec::new();
    // 4-byte synchsafe Data Length Indicator prefix (flag 0x01 in byte 9).
    let payload_len = 1 + 3 + 9 + val.len();
    comm.extend_from_slice(&synchsafe32(payload_len as u32));
    comm.push(3); // UTF-8
    comm.extend_from_slice(b"eng");
    comm.extend_from_slice(b"iTunSMPB\0");
    comm.extend_from_slice(val.as_bytes());

    let mut body = Vec::new();
    body.extend_from_slice(b"COMM");
    body.extend_from_slice(&synchsafe32(comm.len() as u32));
    body.extend_from_slice(&[0x00, 0x01]); // DLI flag
    body.extend_from_slice(&comm);

    let mut tag = Vec::new();
    tag.extend_from_slice(b"ID3");
    tag.extend_from_slice(&[4, 0, 0]); // v2.4.0
    tag.extend_from_slice(&synchsafe32(body.len() as u32));
    tag.extend_from_slice(&body);
    tag
}

fn build_id3v22_itunsmpb(delay: u32, padding: u32, length: u64) -> Vec<u8> {
    let val = format!(" 00000000 {delay:08X} {padding:08X} {length:016X}");
    let mut comm = vec![0u8];
    comm.extend_from_slice(b"eng");
    comm.extend_from_slice(b"iTunSMPB\0");
    comm.extend_from_slice(val.as_bytes());

    let n = comm.len() as u32;
    let mut body = Vec::new();
    body.extend_from_slice(b"COM");
    body.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]);
    body.extend_from_slice(&comm);

    let mut tag = Vec::new();
    tag.extend_from_slice(b"ID3");
    tag.extend_from_slice(&[2, 0, 0]); // v2.2.0
    tag.extend_from_slice(&synchsafe32(body.len() as u32));
    tag.extend_from_slice(&body);
    tag
}

/// Measure amplitude (LSB) of a single frequency `f` Hz in an interleaved PCM channel.
fn goertzel_amp(pcm: &[i16], channels: usize, ch: usize, sr: f64, f: f64) -> f64 {
    let n = pcm.len() / channels;
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    for i in 0..n {
        let x = f64::from(pcm[i * channels + ch]);
        let angle = -2.0 * std::f64::consts::PI * f * (i as f64) / sr;
        re += x * angle.cos();
        im += x * angle.sin();
    }
    2.0 * (re * re + im * im).sqrt() / (n as f64)
}

#[test]
fn frame_last_crc_tracks_ok_bad_unprotected_and_reset() {
    let mut dec = Box::new(Decoder::new());
    let mut pcm = [0i16; 2 * 1152];
    assert_eq!(dec.last_crc(), None);

    // Unprotected frame: last_crc == None.
    let unprot = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let r = dec.decode_frame(&unprot, &mut pcm);
    assert!(r.result.is_ok());
    assert_eq!(dec.last_crc(), None);

    // CRC-protected frame with valid CRC: last_crc == Some(true).
    let mut prot = fixture("valid/m1_cbr128_crc_tone.mp3");
    dec.reset();
    let r = dec.decode_frame(&prot, &mut pcm);
    let (_, fi) = r.result.expect("protected frame decodes");
    assert_eq!(fi.crc_ok, Some(true));
    assert_eq!(dec.last_crc(), Some(true));

    // Flip stored CRC byte (offset 4 in frame 0): frame still decodes, last_crc == Some(false).
    let (at, _) = find_frame(&prot).expect("frame");
    prot[at + 4] ^= 0xFF;
    dec.reset();
    let r = dec.decode_frame(&prot, &mut pcm);
    let (_, fi) = r.result.expect("bad-CRC frame still decodes");
    assert_eq!(fi.crc_ok, Some(false));
    assert_eq!(dec.last_crc(), Some(false));

    // Reset clears last_crc.
    dec.reset();
    assert_eq!(dec.last_crc(), None);

    // Truncated input leaves last_crc as None.
    let r = dec.decode_frame(&prot[..3], &mut pcm);
    assert_eq!(r.result, Err(DecodeError::Truncated));
    assert_eq!(dec.last_crc(), None);
}

#[test]
fn deemphasis_modes_and_reserved_flag() {
    let clean = fixture("valid/m1_cbr192_joint_sweep.mp3");

    // Normal emphasis == 0 stream: Auto and Off are 100% bit-identical.
    let (_, pcm_auto) = decode_stream_all(&clean, 8192, usize::MAX, true, |_| {});
    let (_, pcm_off) = decode_stream_all(&clean, 8192, usize::MAX, true, |s| {
        s.set_deemphasis(DeemphasisMode::Off);
    });
    assert_eq!(pcm_auto, pcm_off);

    // Reserved emphasis == 2 on every frame: Auto ignores it (bit-identical to Off).
    let mut reserved = clean.clone();
    let mut pos = 0;
    while pos + 4 <= reserved.len() {
        let h = parse_header(reserved[pos..pos + 4].try_into().unwrap()).unwrap();
        reserved[pos + 3] = (reserved[pos + 3] & !3) | 2;
        pos += h.frame_len;
    }
    let (_, pcm_res_auto) = decode_stream_all(&reserved, 8192, usize::MAX, true, |_| {});
    assert_eq!(pcm_res_auto, pcm_off);

    // Flag emphasis == 1 (50/15 us) on every frame: Auto == Force5015 on unflagged, Off == plain.
    let mut e5015 = clean.clone();
    pos = 0;
    while pos + 4 <= e5015.len() {
        let h = parse_header(e5015[pos..pos + 4].try_into().unwrap()).unwrap();
        e5015[pos + 3] = (e5015[pos + 3] & !3) | 1;
        pos += h.frame_len;
    }
    let (_, pcm_5015_auto) = decode_stream_all(&e5015, 8192, usize::MAX, true, |_| {});
    let (_, pcm_5015_force) = decode_stream_all(&clean, 8192, usize::MAX, true, |s| {
        s.set_deemphasis(DeemphasisMode::Force5015);
    });
    let (_, pcm_5015_off) = decode_stream_all(&e5015, 8192, usize::MAX, true, |s| {
        s.set_deemphasis(DeemphasisMode::Off);
    });
    assert_eq!(pcm_5015_auto, pcm_5015_force);
    assert_eq!(pcm_5015_off, pcm_off);
    assert_ne!(pcm_5015_auto, pcm_off);

    // Flag emphasis == 3 (CCITT J.17): Auto == ForceJ17 on unflagged, Off == plain.
    let mut ej17 = clean.clone();
    pos = 0;
    while pos + 4 <= ej17.len() {
        let h = parse_header(ej17[pos..pos + 4].try_into().unwrap()).unwrap();
        ej17[pos + 3] = (ej17[pos + 3] & !3) | 3;
        pos += h.frame_len;
    }
    let (_, pcm_j17_auto) = decode_stream_all(&ej17, 8192, usize::MAX, true, |_| {});
    let (_, pcm_j17_force) = decode_stream_all(&clean, 8192, usize::MAX, true, |s| {
        s.set_deemphasis(DeemphasisMode::ForceJ17);
    });
    let (_, pcm_j17_off) = decode_stream_all(&ej17, 8192, usize::MAX, true, |s| {
        s.set_deemphasis(DeemphasisMode::Off);
    });
    assert_eq!(pcm_j17_auto, pcm_j17_force);
    assert_eq!(pcm_j17_off, pcm_off);
    assert_ne!(pcm_j17_auto, pcm_5015_auto);

    // Verify 50/15 us & J.17 frequency response on the sweep: high-frequency band is strongly
    // attenuated relative to the plain decode while low-frequency band stays near 0 dB.
    let ch = 2;
    let sr = 44_100.0;
    let n_samples = pcm_off.len() / ch;
    let mid_hi_start = (n_samples * 3 / 4) * ch;
    let mid_hi_end = (n_samples * 7 / 8) * ch;
    let rms = |slice: &[i16]| -> f64 {
        let s: f64 = slice.iter().map(|&v| f64::from(v) * f64::from(v)).sum();
        (s / slice.len() as f64).sqrt()
    };
    let hi_plain = rms(&pcm_off[mid_hi_start..mid_hi_end]);
    let hi_5015 = rms(&pcm_5015_auto[mid_hi_start..mid_hi_end]);
    let hi_j17 = rms(&pcm_j17_auto[mid_hi_start..mid_hi_end]);
    let db_5015 = 20.0 * (hi_5015 / hi_plain).log10();
    let db_j17 = 20.0 * (hi_j17 / hi_plain).log10();
    assert!(
        (-10.5..-4.0).contains(&db_5015),
        "50/15 us HF attenuation expected -4..-10.5 dB, got {db_5015:.2} dB"
    );
    assert!(
        (-20.0..-12.0).contains(&db_j17),
        "J.17 HF attenuation expected -12..-20 dB, got {db_j17:.2} dB"
    );
    // Low-frequency tone check on m1_cbr128_stereo_tone (440/1000 Hz): 50/15 us changes 440 Hz < 0.5 dB.
    let tone = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let (_, tone_plain) = decode_stream_all(&tone, 8192, usize::MAX, true, |_| {});
    let (_, tone_5015) = decode_stream_all(&tone, 8192, usize::MAX, true, |s| {
        s.set_deemphasis(DeemphasisMode::Force5015);
    });
    let a_plain = goertzel_amp(&tone_plain[4096..20480], 2, 0, sr, 440.0);
    let a_5015 = goertzel_amp(&tone_5015[4096..20480], 2, 0, sr, 440.0);
    let db_440 = 20.0 * (a_5015 / a_plain).log10();
    assert!(
        db_440.abs() < 0.5,
        "50/15 us at 440 Hz should be near 0 dB, got {db_440:+.2} dB"
    );

    // De-emphasis mode persists across Stream::seek().
    let mut st = Box::new(Stream::default());
    let mut win = vec![0u8; 8192];
    let mut src = MemorySource::new(&clean);
    st.open(&mut win, &mut src).unwrap();
    st.set_deemphasis(DeemphasisMode::Force5015);
    assert_eq!(st.deemphasis(), DeemphasisMode::Force5015);
    st.seek(&mut win, &mut src, 10_000).unwrap();
    assert_eq!(st.deemphasis(), DeemphasisMode::Force5015);
}

#[test]
fn itunsmpb_comm_parser_encodings_and_rejection() {
    let want = Some(ItunSmpb {
        delay: 576,
        padding: 1163,
        length: 97_333,
    });
    // ISO-8859-1 (enc=0) and UTF-8 (enc=3)
    for enc in [0u8, 3u8] {
        let mut p = vec![enc];
        p.extend_from_slice(b"engiTunSMPB\0 00000000 00000240 0000048B 0000000000017C35 00000000");
        assert_eq!(parse_itunsmpb_comm(&p), want, "enc {enc}");
    }
    // UTF-16LE with BOM (enc=1)
    let mut u16le = vec![1u8, b'e', b'n', b'g', 0xFF, 0xFE];
    for ch in "iTunSMPB\0 00000000 00000240 0000048B 0000000000017C35".encode_utf16() {
        u16le.extend_from_slice(&ch.to_le_bytes());
    }
    assert_eq!(parse_itunsmpb_comm(&u16le), want);

    // UTF-16LE with second BOM after NUL terminator (enc=1)
    let mut u16le_2bom = vec![1u8, b'e', b'n', b'g', 0xFF, 0xFE];
    for ch in "iTunSMPB\0".encode_utf16() {
        u16le_2bom.extend_from_slice(&ch.to_le_bytes());
    }
    u16le_2bom.extend_from_slice(&[0xFF, 0xFE]);
    for ch in " 00000000 00000240 0000048B 0000000000017C35".encode_utf16() {
        u16le_2bom.extend_from_slice(&ch.to_le_bytes());
    }
    assert_eq!(parse_itunsmpb_comm(&u16le_2bom), want);

    // UTF-16BE without BOM (enc=2)
    let mut u16be = vec![2u8, b'e', b'n', b'g'];
    for ch in "iTunSMPB\0 00000000 00000240 0000048B 0000000000017C35".encode_utf16() {
        u16be.extend_from_slice(&ch.to_be_bytes());
    }
    assert_eq!(parse_itunsmpb_comm(&u16be), want);

    // Reject wrong description, zero length, non-hex
    assert_eq!(
        parse_itunsmpb_comm(b"\x00engOtherTag\0 00000000 00000240 0000048B 0000000000017C35"),
        None
    );
    assert_eq!(
        parse_itunsmpb_comm(b"\x00engiTunSMPB\0 00000000 00000240 0000048B 0000000000000000"),
        None
    );
    assert_eq!(
        parse_itunsmpb_comm(b"\x00engiTunSMPB\0 00000000 ZZZZZZZZ 0000048B 0000000000017C35"),
        None
    );
}

#[test]
fn itunsmpb_gapless_stream_v22_v23_v24_and_lame_precedence() {
    let raw_mp3 = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let (_, raw_pcm) = decode_stream_all(&raw_mp3, 8192, usize::MAX, true, |_| {});
    let raw_samples = raw_pcm.len() / 2;
    let delay = 576u32;
    let lo = (delay as usize) + 529;
    let length = (raw_samples - lo - 634) as u64;
    let want_pcm = &raw_pcm[lo * 2..(lo + length as usize) * 2];

    for (label, tag) in [
        ("v2.3+APIC", build_id3v23_itunsmpb(delay, 1163, length, true)),
        ("v2.4+DLI", build_id3v24_itunsmpb_dli(delay, 1163, length)),
        ("v2.2", build_id3v22_itunsmpb(delay, 1163, length)),
    ] {
        let mut tagged = tag;
        tagged.extend_from_slice(&raw_mp3);
        for (window, chunk, seekable) in [
            (8192, usize::MAX, true),
            (4096, 17, true),
            (4096, 13, false), // forward-only!
        ] {
            let (st, pcm) = decode_stream_all(&tagged, window, chunk, seekable, |_| {});
            assert_eq!(
                st.duration(),
                Some(length),
                "{label} w={window} c={chunk} s={seekable}"
            );
            assert!(st.duration_exact(), "{label}");
            assert_eq!(pcm.len() / 2, length as usize, "{label}");
            assert_eq!(pcm, want_pcm, "{label} w={window} c={chunk} s={seekable}");
        }
    }

    // LAME tag precedence: prepending a conflicting iTunSMPB tag before a LAME-tagged MP3 must
    // still honour the LAME tag, not the iTunSMPB tag.
    let lame_mp3 = fixture("container/lame_cbr128_stereo.mp3");
    let (st_lame, pcm_lame) = decode_stream_all(&lame_mp3, 8192, usize::MAX, true, |_| {});
    let mut both = build_id3v23_itunsmpb(200, 300, 12_345, false);
    both.extend_from_slice(&lame_mp3);
    let (st_both, pcm_both) = decode_stream_all(&both, 8192, usize::MAX, true, |_| {});
    assert_eq!(st_both.duration(), st_lame.duration());
    assert_eq!(pcm_both, pcm_lame);
}

#[test]
fn mid_stream_reservoir_underflow_mutes_initial_starved_frames() {
    // Take a CRC-protected Layer III stream and cut it at a frame where main_data_begin > 0
    // (find the first frame whose mdb > 0, or if tone has mdb == 0 try sweep).
    let full = fixture("valid/m1_cbr192_joint_sweep.mp3");
    let (_, twin_pcm) = decode_stream_all(&full, 8192, usize::MAX, true, |_| {});

    let mut offsets = Vec::new();
    let mut pos = 0;
    while pos + 4 <= full.len() {
        let h = parse_header(full[pos..pos + 4].try_into().unwrap()).unwrap();
        let si_off = pos + if h.protected { 6 } else { 4 };
        let mdb = ((full[si_off] as usize) << 1) | ((full[si_off + 1] as usize) >> 7);
        offsets.push((pos, mdb));
        pos += h.frame_len;
    }
    let cut_idx = offsets
        .iter()
        .position(|&(_, mdb)| mdb > 100)
        .expect("sweep has frames with reservoir usage");
    let cut_bytes = &full[offsets[cut_idx].0..];

    // Frame API still returns Bad for the starved frame 0 (SPEC 6 unchanged).
    let mut dec = Box::new(Decoder::new());
    let mut fbuf = [0i16; 2 * 1152];
    assert_eq!(dec.decode_frame(cut_bytes, &mut fbuf).result, Err(DecodeError::Bad));

    // Stream API emits silent frames for initial reservoir underflow, keeping exact length and
    // zero lost frames relative to the twin from frame 3 onward.
    let (st, cut_pcm) = decode_stream_all(cut_bytes, 8192, usize::MAX, true, |_| {});
    let spf = 1152usize;
    let ch = 2usize;
    let expected_twin = &twin_pcm[cut_idx * spf * ch..];
    assert_eq!(cut_pcm.len(), expected_twin.len(), "zero frames lost");
    // Frame 0 is muted (digital silence).
    assert!(cut_pcm[..spf * ch].iter().all(|&s| s == 0));
    // From frame 3 onward, output is bit-identical to the pristine twin.
    let check_from = 3 * spf * ch;
    assert_eq!(cut_pcm[check_from..], expected_twin[check_from..]);
    assert!(st.skipped_frames() >= 1);

    // seek(0) reproduces the exact same PCM as open().
    let mut st2 = Box::new(Stream::default());
    let mut win = vec![0u8; 8192];
    let mut src = MemorySource::new(cut_bytes);
    st2.open(&mut win, &mut src).unwrap();
    let mut tmp = vec![0i16; 2 * 1152];
    let _ = st2.read(&mut win, &mut src, &mut tmp).unwrap();
    st2.seek(&mut win, &mut src, 0).unwrap();
    let mut after_seek0 = Vec::new();
    loop {
        let n = st2.read(&mut win, &mut src, &mut tmp).unwrap();
        if n == 0 {
            break;
        }
        after_seek0.extend_from_slice(&tmp[..n * ch]);
    }
    assert_eq!(after_seek0, cut_pcm);
}

#[test]
fn optional_plc_default_off_and_conceals_dropped_frames() {
    let clean = fixture("valid/m1_cbr128_stereo_tone.mp3");
    let (_, clean_pcm) = decode_stream_all(&clean, 8192, usize::MAX, true, |_| {});

    // Locate frame 20 and corrupt its side info (and frames 21-22) so 3 frames fail to decode
    // without breaking their valid headers.
    let mut offsets = Vec::new();
    let mut pos = 0;
    while pos + 4 <= clean.len() {
        let h = parse_header(clean[pos..pos + 4].try_into().unwrap()).unwrap();
        offsets.push((pos, h.frame_len));
        pos += h.frame_len;
    }
    let mut damaged = clean.clone();
    // Set part2_3_length bits huge (0xFF) across side info of frames 20, 21, 22 so decode returns Bad.
    for &(off, _) in &offsets[20..23] {
        for b in &mut damaged[off + 4..off + 36] {
            *b = 0xFF;
        }
    }

    // Default (PLC off): dropped frames omit samples, so total length shrinks.
    let (st_off, pcm_off) = decode_stream_all(&damaged, 8192, usize::MAX, true, |s| {
        assert!(!s.plc());
    });
    assert!(st_off.skipped_frames() >= 3);
    assert!(pcm_off.len() < clean_pcm.len());

    // PLC on: total sample count stays continuous (equals clean_pcm.len()!).
    let (st_plc, pcm_plc) = decode_stream_all(&damaged, 8192, usize::MAX, true, |s| {
        s.set_plc(true);
        assert!(s.plc());
    });
    assert_eq!(st_plc.skipped_frames(), st_off.skipped_frames());
    assert_eq!(pcm_plc.len(), clean_pcm.len());

    // Frame 20 (first concealed): smooth ramp-down, tail of frame 20 is digital silence.
    let spf = 1152usize;
    let ch = 2usize;
    let f20_tail = &pcm_plc[(20 * spf + 300) * ch..21 * spf * ch];
    assert!(f20_tail.iter().all(|&s| s == 0), "tail of first concealed frame must be silent");
    // Frame 21 (second consecutive concealed): completely silent.
    let f21 = &pcm_plc[21 * spf * ch..22 * spf * ch];
    assert!(f21.iter().all(|&s| s == 0), "second concealed frame must be silent");

    // PLC persists across seek(), and open() resets it to false.
    let mut st = Box::new(Stream::default());
    let mut win = vec![0u8; 8192];
    let mut src = MemorySource::new(&damaged);
    st.open(&mut win, &mut src).unwrap();
    st.set_plc(true);
    st.seek(&mut win, &mut src, 10_000).unwrap();
    assert!(st.plc());
    st.open(&mut win, &mut src).unwrap();
    assert!(!st.plc());
}

#[test]
fn vbr_build_index_and_seek_indexed_are_sample_exact() {
    // 1. Tagless VBR: strip the Xing/Info frame from container/lame_vbr2_joint.mp3 so there is
    //    NO TOC and NO exact frame count until build_index() runs!
    let tagged_vbr = fixture("container/lame_vbr2_joint.mp3");
    let (_, h0) = find_frame(&tagged_vbr).unwrap();
    let tagless_vbr = tagged_vbr[h0.frame_len..].to_vec();

    let (st_seq, seq_pcm) = decode_stream_all(&tagless_vbr, 8192, usize::MAX, true, |_| {});
    let ch = usize::from(st_seq.channels());
    let total_samples = (seq_pcm.len() / ch) as u64;
    assert!(!st_seq.duration_exact(), "tagless VBR starts with estimated duration");

    // Test with full-resolution buffer, tiny compacted buffer (8 entries -> power-of-2 compaction),
    // and 1-entry buffer.
    for cap in [512usize, 8, 1] {
        let mut st = Box::new(Stream::default());
        let mut win = vec![0u8; 8192];
        let mut src = MemorySource::new(&tagless_vbr);
        st.open(&mut win, &mut src).unwrap();

        let mut index = vec![SeekEntry::default(); cap];
        let count = st.build_index(&mut win, &mut src, &mut index).unwrap();
        assert!(count >= 1 && count <= cap);
        assert!(st.duration_exact(), "build_index upgrades duration to exact");
        assert_eq!(st.duration(), Some(total_samples));
        assert_eq!(st.tell(), 0);
        // Entries must be strictly monotonic in both offset and frame.
        for pair in index[..count].windows(2) {
            assert!(pair[0].offset < pair[1].offset);
            assert!(pair[0].frame < pair[1].frame);
        }

        // Sample-exact seek at arbitrary mid-frame sample offsets across the track.
        let targets = [
            0u64,
            373,
            1152,
            1152 * 5 + 777,
            total_samples / 3 + 19,
            total_samples / 2 + 511,
            total_samples.saturating_sub(3000),
            total_samples.saturating_sub(17),
            total_samples,
            total_samples + 50_000,
        ];
        let mut buf = vec![0i16; 1152 * ch];
        for &target in &targets {
            st.seek_indexed(&mut win, &mut src, &index[..count], target)
                .unwrap();
            let clamped = target.min(total_samples);
            assert_eq!(st.tell(), clamped, "cap={cap} target={target}");
            let mut got = Vec::new();
            loop {
                let n = st.read(&mut win, &mut src, &mut buf).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n * ch]);
            }
            let want = &seq_pcm[clamped as usize * ch..];
            assert_eq!(got.len(), want.len(), "cap={cap} target={target}");
            let max_diff = got
                .iter()
                .zip(want)
                .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "cap={cap} target={target}: max_diff {max_diff} > 1 LSB"
            );
        }
    }

    // 2. Calling build_index mid-playback restores the exact playback position.
    let mut st = Box::new(Stream::default());
    let mut win = vec![0u8; 8192];
    let mut src = MemorySource::new(&tagless_vbr);
    st.open(&mut win, &mut src).unwrap();
    let mut buf = vec![0i16; 500 * ch];
    let n1 = st.read(&mut win, &mut src, &mut buf).unwrap();
    assert_eq!(n1, 500);
    let mut index = vec![SeekEntry::default(); 32];
    let count = st.build_index(&mut win, &mut src, &mut index).unwrap();
    assert!(count > 0);
    assert_eq!(st.tell(), 500);
    let mut rest = Vec::new();
    let mut fbuf = vec![0i16; 1152 * ch];
    loop {
        let n = st.read(&mut win, &mut src, &mut fbuf).unwrap();
        if n == 0 {
            break;
        }
        rest.extend_from_slice(&fbuf[..n * ch]);
    }
    assert_eq!(rest.len(), seq_pcm[500 * ch..].len());
    let max_diff = rest
        .iter()
        .zip(&seq_pcm[500 * ch..])
        .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
        .max()
        .unwrap_or(0);
    assert!(max_diff <= 1, "mid-playback build_index restore max_diff {max_diff}");

    // 3. LAME-tagged VBR: build_index respects LAME gapless trim (lo & hi) and matches sequential.
    let (_, lame_seq) = decode_stream_all(&tagged_vbr, 8192, usize::MAX, true, |_| {});
    let mut st_l = Box::new(Stream::default());
    let mut src_l = MemorySource::new(&tagged_vbr);
    st_l.open(&mut win, &mut src_l).unwrap();
    let mut lidx = vec![SeekEntry::default(); 64];
    let lcnt = st_l.build_index(&mut win, &mut src_l, &mut lidx).unwrap();
    assert_eq!(st_l.duration(), Some((lame_seq.len() / ch) as u64));
    let target = (lame_seq.len() / ch / 2 + 123) as u64;
    st_l.seek_indexed(&mut win, &mut src_l, &lidx[..lcnt], target)
        .unwrap();
    assert_eq!(st_l.tell(), target);
    let mut got_l = Vec::new();
    loop {
        let n = st_l.read(&mut win, &mut src_l, &mut fbuf).unwrap();
        if n == 0 {
            break;
        }
        got_l.extend_from_slice(&fbuf[..n * ch]);
    }
    assert_eq!(got_l.len(), lame_seq[target as usize * ch..].len());
    let max_diff_l = got_l
        .iter()
        .zip(&lame_seq[target as usize * ch..])
        .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
        .max()
        .unwrap_or(0);
    assert!(max_diff_l <= 1, "LAME VBR indexed seek max_diff {max_diff_l}");

    // 4. Forward-only source returns Unsupported; empty slice returns Arg.
    let mut st_fwd = Box::new(Stream::default());
    let mut src_fwd = CustomSrc::new(&tagless_vbr, usize::MAX, false);
    st_fwd.open(&mut win, &mut src_fwd).unwrap();
    assert_eq!(
        st_fwd.build_index(&mut win, &mut src_fwd, &mut index),
        Err(StreamError::Unsupported)
    );
    assert_eq!(
        st_fwd.seek_indexed(&mut win, &mut src_fwd, &index[..1], 1000),
        Err(StreamError::Unsupported)
    );
    let mut st_arg = Box::new(Stream::default());
    let mut src_arg = MemorySource::new(&tagless_vbr);
    st_arg.open(&mut win, &mut src_arg).unwrap();
    assert_eq!(
        st_arg.build_index(&mut win, &mut src_arg, &mut []),
        Err(StreamError::Arg)
    );
}
