//! Per-call work counters (SPEC 7, "Bounded work"; `docs/bounded-work.md`), built only with the
//! `work` feature. `Stream::work` and `Decoder::work` return the counts of the last call.

/// The compaction constant of `docs/bounded-work.md`: window compaction moves at most
/// `A * bytes + window * (frames + 2)` bytes per call.
pub const A: u64 = 8;

/// What one `open`, `read`, `seek` or `decode_frame` call did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work {
    /// Bytes examined by search loops: positions the sync search visits, bytes the non-zero
    /// checks read, and zero bytes the zero-run scan compares.
    pub scan: u64,
    /// Bytes moved by window compaction.
    pub moved: u64,
    /// Rejected header candidates (C).
    pub cands: u64,
    /// Frames decoded, dropped or scanned (F).
    pub frames: u64,
    /// Bytes held at the call's start plus bytes the call read from its source (B).
    pub bytes: u64,
}

impl Work {
    /// The per-call invariants of `docs/bounded-work.md`: `scan <= 3B + 64C` and
    /// `moved <= A·B + W(F + 2)`, with `window` = W (0 for the frame API).
    pub fn check(&self, window: usize) -> Result<(), &'static str> {
        let scan_limit = self
            .bytes
            .saturating_mul(3)
            .saturating_add(self.cands.saturating_mul(64));
        if self.scan > scan_limit {
            return Err("scan > 3B + 64C");
        }
        let w = window as u64;
        let moved_limit = self
            .bytes
            .saturating_mul(A)
            .saturating_add(w.saturating_mul(self.frames.saturating_add(2)));
        if self.moved > moved_limit {
            return Err("moved > A*B + W(F + 2)");
        }
        Ok(())
    }
}
