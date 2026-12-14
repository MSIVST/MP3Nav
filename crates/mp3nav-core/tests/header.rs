mod common;
use common::*;
use mp3nav_core::header::*;

#[test]
fn mpeg1_l3_128k() {
    let h = parse_header([0xFF, 0xFB, 0x90, 0x64]).unwrap();
    assert_eq!(
        (
            h.version,
            h.layer,
            h.protected,
            h.bitrate,
            h.sample_rate,
            h.padding
        ),
        (Version::Mpeg1, Layer::III, false, 128_000, 44_100, false)
    );
    assert_eq!(
        (
            h.mode,
            h.mode_extension,
            h.frame_len,
            h.channels(),
            h.granules(),
            h.side_info_len()
        ),
        (Mode::JointStereo, 2, 417, 2, 2, 32)
    );
}
#[test]
fn padding_adds_one() {
    assert_eq!(
        parse_header([0xFF, 0xFB, 0x92, 0x64]).unwrap().frame_len,
        418
    );
}
#[test]
fn mpeg2_l3_mono() {
    let h = parse_header([0xFF, 0xF3, 0x48, 0xC4]).unwrap();
    assert_eq!(
        (
            h.version,
            h.bitrate,
            h.sample_rate,
            h.frame_len,
            h.mode,
            h.side_info_len(),
            h.samples_per_frame()
        ),
        (Version::Mpeg2, 32_000, 16_000, 144, Mode::Mono, 9, 576)
    );
    assert!(h.is_lsf());
}
#[test]
fn mpeg25_l3() {
    let h = parse_header([0xFF, 0xE3, 0x18, 0xC4]).unwrap();
    assert_eq!(
        (h.version, h.bitrate, h.sample_rate, h.frame_len),
        (Version::Mpeg25, 8_000, 8_000, 72)
    );
}
#[test]
fn layer1_and_2_lengths() {
    assert_eq!(
        parse_header([0xFF, 0xFF, 0x90, 0x00]).unwrap().frame_len,
        312
    );
    assert_eq!(
        parse_header([0xFF, 0xFD, 0xA0, 0x00]).unwrap().frame_len,
        626
    );
}
#[test]
fn rejects() {
    assert_eq!(
        parse_header([0xFF, 0x7B, 0x90, 0x64]),
        Err(HeaderError::NoSync)
    );
    assert_eq!(
        parse_header([0xFF, 0xEB, 0x90, 0x64]),
        Err(HeaderError::Reserved)
    ); // version 01
    assert_eq!(
        parse_header([0xFF, 0xF9, 0x90, 0x64]),
        Err(HeaderError::Reserved)
    ); // layer 00
    assert_eq!(
        parse_header([0xFF, 0xFB, 0x00, 0x64]),
        Err(HeaderError::FreeFormat)
    );
    assert_eq!(
        parse_header([0xFF, 0xFB, 0xF0, 0x64]),
        Err(HeaderError::BadBitrate)
    );
    assert_eq!(
        parse_header([0xFF, 0xFB, 0x9C, 0x64]),
        Err(HeaderError::BadSampleRate)
    );
}
#[test]
fn fixtures_chain() {
    let files = layer3_valid();
    assert!(!files.is_empty());
    for p in files {
        let d = read(&p);
        let (mut off, _) = find_frame(&d).unwrap_or_else(|| panic!("{p:?}: no frame"));
        let mut n = 0;
        while d.len() - off >= 4 {
            if &d[off..off + 3] == b"TAG" {
                break;
            }
            let h = parse_header([d[off], d[off + 1], d[off + 2], d[off + 3]])
                .unwrap_or_else(|e| panic!("{p:?}: offset {off}: {e:?}"));
            off += h.frame_len;
            n += 1;
        }
        assert!(n >= 20, "{p:?}: only {n} frames");
    }
}
#[test]
fn crc_fixture() {
    let p = fixtures().join("valid").join("m1_cbr128_crc_tone.mp3");
    let mut d = read(p);
    let (mut off, h0) = find_frame(&d).unwrap();
    let first = off;
    let mut n = 0;
    while d.len() - off >= 4 {
        let h = parse_header([d[off], d[off + 1], d[off + 2], d[off + 3]]);
        let Ok(h) = h else { break };
        if off + h.frame_len > d.len() {
            break;
        }
        assert!(h.protected, "frame {n} unprotected");
        assert_eq!(
            crc_ok(&d[off..off + h.frame_len], &h),
            Some(true),
            "frame {n}"
        );
        off += h.frame_len;
        n += 1;
    }
    assert!(n >= 20);
    d[first + 6] ^= 1;
    assert_eq!(crc_ok(&d[first..first + h0.frame_len], &h0), Some(false));
}
#[test]
fn crc_unprotected_is_none() {
    let h = parse_header([0xFF, 0xFB, 0x90, 0x64]).unwrap();
    assert_eq!(crc_ok(&[0u8; 417], &h), None);
}
#[test]
fn bitreader_past_end_reads_zero() {
    let mut b = mp3nav_core::bits::BitReader::new(&[0xA5]);
    assert_eq!(b.read(4), 0xA);
    assert_eq!(b.read(8), 0x50);
    assert_eq!(b.read(32), 0);
    assert_eq!(b.pos(), 44);
}
#[test]
fn bitwriter_roundtrip() {
    let mut w = BitWriter::new();
    w.put(0b101, 3);
    w.put(0x1FF, 9);
    let mut r = mp3nav_core::bits::BitReader::new(w.bytes());
    assert_eq!(r.read(3), 0b101);
    assert_eq!(r.peek(9), 0x1FF);
    r.skip(9);
    assert_eq!(r.pos(), 12);
}
