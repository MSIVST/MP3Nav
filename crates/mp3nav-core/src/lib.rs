//! Clean-room MPEG audio decoder core (see spec/SPEC.md).
#![no_std]
#![forbid(unsafe_code)]

pub mod bits;
pub mod crc;
pub mod decoder;
pub mod header;
pub mod l12;
pub mod l3;
pub mod stream;
pub mod synth;
pub mod tables;
#[cfg(feature = "work")]
pub mod work;
