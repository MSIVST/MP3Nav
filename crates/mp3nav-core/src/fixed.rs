//! Fixed-point multiply shared by the Layer III filters and the synthesis.

/// floor(a b / 2^32). ARMv6 does this in one instruction (`smmul`, or `smmla` with the sum
/// after it), against about six for a rounded 64-bit product; LLVM does not select the rounding
/// forms (`smmulr`) for `+ (1 << 31)`. A Q31 product is twice this, at most 2 units low.
#[inline(always)]
pub fn mulh(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}
