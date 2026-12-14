//! Bit-granular CRC-16 (ISO/IEC 11172-3 2.4.3.1; SPEC 4.1).
use mp3nav_core::crc::{crc16, crc16_bits};

fn lcg(s: &mut u64) -> u64 {
    *s = s
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *s >> 33
}

fn random_bytes(s: &mut u64, len: usize) -> Vec<u8> {
    (0..len).map(|_| lcg(s) as u8).collect()
}

/// Bit-at-a-time reference; bits past the end of `d` are 0.
fn reference(mut crc: u16, d: &[u8], nbits: usize) -> u16 {
    for i in 0..nbits {
        let bit = d.get(i / 8).map_or(0, |b| (b >> (7 - i % 8)) & 1) as u16;
        let fb = (crc >> 15) ^ bit;
        crc <<= 1;
        if fb != 0 {
            crc ^= 0x8005;
        }
    }
    crc
}

#[test]
fn crc_bits_matches_bitwise_reference() {
    let mut s = 1;
    for n in 0..64 {
        let d = random_bytes(&mut s, n * 40 / 63);
        for nbits in 0..=8 * d.len() + 9 {
            assert_eq!(
                crc16_bits(0xFFFF, &d, nbits),
                reference(0xFFFF, &d, nbits),
                "len {} nbits {nbits}",
                d.len()
            );
        }
    }
}

#[test]
fn crc_bits_extends_crc16() {
    let mut s = 7;
    for n in 0..=40 {
        let d = random_bytes(&mut s, n);
        assert_eq!(crc16(&d), crc16_bits(0xFFFF, &d, 8 * d.len()));
        for k in 0..=d.len() {
            let (a, b) = d.split_at(k);
            assert_eq!(
                crc16_bits(crc16_bits(0xFFFF, a, 8 * k), b, 8 * b.len()),
                crc16(&d)
            );
        }
    }
}
