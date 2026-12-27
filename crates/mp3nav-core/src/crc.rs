//! CRC-16 used by MPEG audio frame protection (ISO 11172-3 2.4.3.1).

/// Polynomial 0x8005, initial value 0xFFFF, MSB first.
#[optimize(size)]
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Continues a CRC-16 (polynomial 0x8005, MSB first) from `crc` over the first `nbits` bits of
/// `data`. Bits past the end of `data` count as 0.
#[optimize(size)]
pub fn crc16_bits(mut crc: u16, data: &[u8], nbits: usize) -> u16 {
    for i in 0..nbits {
        let byte = data.get(i >> 3).copied().unwrap_or(0);
        let bit = ((byte >> (7 - (i & 7))) & 1) as u16;
        let feedback = (crc >> 15) ^ bit;
        crc <<= 1;
        if feedback != 0 {
            crc ^= 0x8005;
        }
    }
    crc
}
