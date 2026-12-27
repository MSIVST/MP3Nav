//! Layer I and II requantisation (SPEC 4.3, 5).

/// 2^(-r/3) in Q32, r = 0, 1, 2.
const CBRT_HALF_Q32: [i64; 3] = [4_294_967_296, 3_408_917_802, 2_705_659_852];

/// Q26 of (2v - (levels - 1)) / levels * 2^(1 - scf/3) for scalefactor index `scf` 0-63 (63,
/// which 11172-3's table omits, is 2^-20: SPEC 4.3, ledger R9). Returns 0 for `scf > 63`,
/// `levels == 0` or `levels > 65535` (no quantiser has more). Values of `v` above 2 * levels (never carried by a stream) are clamped.
#[optimize(size)]
pub fn dequantize(v: u32, levels: u32, scf: u32) -> i32 {
    if scf > 63 || levels == 0 || levels > 65_535 {
        return 0;
    }
    let l = (levels as i64).max(1);
    let v = (v as i64).min(2 * l);
    let n = 2 * v - (l - 1);
    let c = CBRT_HALF_Q32.get((scf % 3) as usize).copied().unwrap_or(0);
    // Q32 of |s''| * 2^(-r/3), rounded.
    let t = (n.abs() * c + l / 2) / l;
    // 2^(1 - q) in Q26 from Q32: shift right by 5 + q.
    let shift = 5 + scf / 3;
    let mag = ((t + (1i64 << (shift - 1))) >> shift) as i32;
    if n < 0 { -mag } else { mag }
}
