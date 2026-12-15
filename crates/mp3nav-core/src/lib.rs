//! Clean-room MPEG audio decoder core (see spec/SPEC.md).
#![no_std]
#![forbid(unsafe_code)]
// `optimize(size)` on the Layer I/II code of the ARM builds (always the pinned nightly): it keeps
// the opt-level 3 firmware blob inside its slot.
#![cfg_attr(target_arch = "arm", feature(optimize_attribute))]

pub mod bits;
pub mod crc;
pub mod decoder;
mod fixed;
pub mod header;
pub mod l12;
pub mod l3;
pub mod stream;
pub mod synth;
pub mod tables;
#[cfg(feature = "work")]
pub mod work;
