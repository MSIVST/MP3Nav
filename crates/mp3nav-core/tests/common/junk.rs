//! The `alt` and `desc` junk kinds of `tools/arm/make_junk.py` (ruling R24), byte for byte: the
//! first 20,000 B of `valid/m1_cbr128_stereo_tone.mp3`, the kind's unit repeated
//! `len / unit + 1` times, then the last 20,000 B of the same file (`make_junk.build`).

/// The shorter junk length of `make_junk.py` (512 KiB).
pub const SHORT: usize = 512 * 1024;

/// `ALT`: 0x01, 32 x (FF FB E8 00: 1,440 B; FF FB 7A 00: 433 B), 182 x 0x01, 1,000 B of 01 00,
/// 5,700 zeros, 0x01. The look-aheads alternate between the long zero run and the 01 00 zone.
pub fn alt_unit() -> Vec<u8> {
    let mut u = vec![0x01];
    for _ in 0..32 {
        u.extend_from_slice(&[0xFF, 0xFB, 0xE8, 0x00, 0xFF, 0xFB, 0x7A, 0x00]);
    }
    u.extend(std::iter::repeat_n(0x01, 182));
    for _ in 0..500 {
        u.extend_from_slice(&[0x01, 0x00]);
    }
    u.extend(std::iter::repeat_n(0x00, 5700));
    u.push(0x01);
    u
}

/// `DESC`: 0x01, MPEG-1 Layer III 44.1 kHz headers of bitrate 320 down to 32 kbit/s (1,044 to 104 B),
/// 4 B apart, then 1,100 zeros and 0x01: the look-aheads move backwards through the one zero run.
pub fn desc_unit() -> Vec<u8> {
    let mut u = vec![0x01];
    for i in (1..=14u8).rev() {
        u.extend_from_slice(&[0xFF, 0xFB, i << 4, 0x00]);
    }
    u.extend(std::iter::repeat_n(0x00, 1100));
    u.push(0x01);
    u
}

fn build(unit: &[u8], len: usize) -> Vec<u8> {
    let tone = super::read(
        super::fixtures()
            .join("valid")
            .join("m1_cbr128_stereo_tone.mp3"),
    );
    let mut v = tone[..20_000].to_vec();
    for _ in 0..len / unit.len() + 1 {
        v.extend_from_slice(unit);
    }
    v.extend_from_slice(&tone[tone.len() - 20_000..]);
    v
}

/// `junk_alt_*` of `make_junk.py` with `len` bytes of junk (at least).
pub fn alt(len: usize) -> Vec<u8> {
    build(&alt_unit(), len)
}

/// `junk_desc_*` of `make_junk.py` with `len` bytes of junk (at least).
pub fn desc(len: usize) -> Vec<u8> {
    build(&desc_unit(), len)
}
