//! Clean-room MPEG audio decoder core (see spec/SPEC.md).
#![no_std]
#![forbid(unsafe_code)]
// Host stable 1.101.0 stabilizes `#[optimize(size)]` / `#[optimize(speed)]` on functions, while
// ARM builds still invoke the pinned 1.98.0-nightly (2026-06-23) where the feature gate is needed.
#![cfg_attr(target_arch = "arm", feature(optimize_attribute))]

pub mod bits;
pub mod crc;
pub mod decoder;
pub mod deemphasis;
mod fixed;
pub mod header;
pub mod l12;
pub mod l3;
pub mod stream;
pub mod synth;
pub mod tables;
#[cfg(feature = "work")]
pub mod work;
