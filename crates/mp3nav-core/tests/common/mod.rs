#![allow(dead_code)]
use std::path::PathBuf;

pub fn fixtures() -> PathBuf {
    match std::env::var_os("MP3NAV_FIXTURES") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(r"C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures"),
    }
}

/// Layer III valid fixtures: valid/m1_*, m2_*, m25_* (not ff_*, not l2_*), sorted.
pub fn layer3_valid() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(fixtures().join("valid"))
        .expect("fixtures/valid readable")
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.ends_with(".mp3")
                && (n.starts_with("m1_") || n.starts_with("m2_") || n.starts_with("m25_"))
        })
        .collect();
    v.sort();
    v
}

pub fn read(p: impl AsRef<std::path::Path>) -> Vec<u8> {
    std::fs::read(p).expect("readable file")
}

/// MSB-first bit writer for building synthetic bitstreams.
#[derive(Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    nbits: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn put(&mut self, value: u32, nbits: u32) {
        for i in (0..nbits).rev() {
            if self.nbits % 8 == 0 {
                self.bytes.push(0);
            }
            let bit = ((value >> i) & 1) as u8;
            *self.bytes.last_mut().unwrap() |= bit << (7 - self.nbits % 8);
            self.nbits += 1;
        }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}
