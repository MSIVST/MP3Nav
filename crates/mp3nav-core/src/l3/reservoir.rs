//! Bit reservoir: main-data bytes of preceding frames (ISO/IEC 11172-3 2.4.1.7, `main_data_begin`).
use core::ops::Range;

/// Capacity: 511 bytes of history plus the largest main data (1,405 bytes) fit with room to spare.
pub const RESERVOIR_BYTES: usize = 2048;

/// Largest history kept before a frame's main data is appended (`main_data_begin` is at most 511).
const MAX_HISTORY: usize = 511;

/// Main-data stream of recent frames. All-zero is a valid, empty reservoir.
#[repr(C)]
pub struct Reservoir {
    buf: [u8; RESERVOIR_BYTES],
    len: u16,
}

impl Reservoir {
    pub const fn new() -> Self {
        Reservoir {
            buf: [0; RESERVOIR_BYTES],
            len: 0,
        }
    }

    /// Drop all held bytes; the next frames referencing history are starved.
    pub fn reset(&mut self) {
        self.len = 0;
    }

    /// The held bytes (history followed by the newest frame's main data).
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }

    /// Append `frame_main` after at most 511 bytes of older history. Returns the range in
    /// `bytes()` of this frame's main data, which starts `main_data_begin` bytes before
    /// `frame_main`. Returns `None` when less history than that is held; the bytes are still
    /// appended. A `frame_main` longer than `RESERVOIR_BYTES - 511` cannot occur in a valid
    /// stream; it drops all history, keeps its last `RESERVOIR_BYTES` bytes, and returns `None`.
    pub fn push_frame(
        &mut self,
        main_data_begin: usize,
        frame_main: &[u8],
    ) -> Option<Range<usize>> {
        let n = frame_main.len();
        if n > RESERVOIR_BYTES - MAX_HISTORY {
            let kept = n.min(RESERVOIR_BYTES);
            self.buf[..kept].copy_from_slice(&frame_main[n - kept..]);
            self.len = kept as u16;
            return None;
        }
        // `len` never exceeds the buffer; the clamp lets the compiler prove that (no panic path,
        // SPEC 3).
        let held = (self.len as usize).min(RESERVOIR_BYTES);
        let keep = held.min(MAX_HISTORY);
        // Chunked shift via an 8-byte scratch (plan 5), not copy_within: the latter pulls
        // the 968 B compiler_builtins memmove into the size build for this one ≤511-byte
        // shift. The scratch makes each chunk overlap-safe; the tail is a byte loop.
        let shift = held - keep;
        let mut i = 0;
        while i + 8 <= keep {
            let Some(src) = self.buf.get(shift + i..shift + i + 8) else {
                break;
            };
            let Ok(tmp) = <&[u8; 8]>::try_from(src) else {
                break;
            };
            let tmp = *tmp;
            if let Some(dst) = self.buf.get_mut(i..i + 8) {
                if let Ok(dst) = <&mut [u8; 8]>::try_from(dst) {
                    *dst = tmp;
                }
            }
            i += 8;
        }
        while i < keep {
            let b = self.buf.get(shift + i).copied();
            if let (Some(b), Some(d)) = (b, self.buf.get_mut(i)) {
                *d = b;
            }
            i += 1;
        }
        self.buf[keep..keep + n].copy_from_slice(frame_main);
        self.len = (keep + n) as u16;
        if main_data_begin > keep {
            None
        } else {
            Some(keep - main_data_begin..keep + n)
        }
    }
}

impl Default for Reservoir {
    fn default() -> Self {
        Self::new()
    }
}
