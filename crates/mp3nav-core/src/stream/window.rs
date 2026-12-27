//! Input window bookkeeping. The bytes live in a caller-provided slice passed to every call.

use super::source::Source;

/// Bookkeeping for a byte window: `buf[start..end]` holds the unread bytes, and `buf[0]` is
/// source offset `offset`. All-zero is a valid (empty, not at end) window.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Window {
    offset: u64,
    limit: u64,
    start: u32,
    end: u32,
    eof: u8,
    /// Bytes moved by compaction and bytes read, since `begin_work` (`work` feature).
    #[cfg(feature = "work")]
    moved: u64,
    #[cfg(feature = "work")]
    read: u64,
}

impl Window {
    /// Empty, and the next byte is source offset `pos`.
    pub fn reset_at(&mut self, pos: u64) {
        self.offset = pos;
        self.start = 0;
        self.end = 0;
        self.eof = 0;
    }

    /// Compacts, then reads from `src` until the buffer is full or the input ends. Does nothing
    /// when no byte can enter the view: at the end of the input, or when everything up to the
    /// limit is held. Compacting there would move the held bytes again for each candidate the
    /// search rejects, for no new byte (`docs/bounded-work.md`).
    pub fn fill(&mut self, buf: &mut [u8], src: &mut dyn Source) {
        let limit_held = self
            .limit_end()
            .is_some_and(|lim| self.offset.saturating_add(u64::from(self.end)) >= lim);
        if self.eof == 0 && !limit_held {
            self.compact_and_read(buf, src);
        }
    }

    /// Moves the held bytes to the front, then reads until the buffer is full or the input ends.
    fn compact_and_read(&mut self, buf: &mut [u8], src: &mut dyn Source) {
        let cap = buf.len().min(u32::MAX as usize);
        let start = (self.start as usize).min(cap);
        let end = (self.end as usize).clamp(start, cap);
        if start > 0 {
            #[cfg(feature = "work")]
            {
                self.moved += (end - start) as u64;
            }
            // A byte loop, not copy_within: its range check is a panic path that the size build keeps.
            for i in 0..end - start {
                let b = buf.get(start + i).copied();
                if let (Some(b), Some(d)) = (b, buf.get_mut(i)) {
                    *d = b;
                }
            }
            self.offset = self.offset.saturating_add(start as u64);
        }
        let mut end = end - start;
        self.start = 0;
        while end < cap && self.eof == 0 {
            let n = match buf.get_mut(end..cap) {
                Some(free) => src.read(free).min(cap - end),
                None => 0,
            };
            if n == 0 {
                self.eof = 1;
            }
            #[cfg(feature = "work")]
            {
                self.read += n as u64;
            }
            end += n;
        }
        self.end = end as u32;
    }

    /// The unread bytes, capped at the limit.
    pub fn data<'b>(&self, buf: &'b [u8]) -> &'b [u8] {
        let start = self.start as usize;
        let mut end = (self.end as usize).min(buf.len());
        if let Some(lim) = self.limit_end() {
            let room = lim.saturating_sub(self.pos());
            end = end.min(start.saturating_add(usize::try_from(room).unwrap_or(usize::MAX)));
        }
        buf.get(start..end).unwrap_or(&[])
    }

    pub fn consume(&mut self, n: usize) {
        let s = (self.start as usize).saturating_add(n);
        self.start = s.min(self.end as usize) as u32;
    }

    /// Bytes held: read and not yet consumed, the limit aside.
    #[cfg(feature = "work")]
    pub fn held(&self) -> u64 {
        u64::from(self.end.saturating_sub(self.start))
    }

    /// Starts counting a call's work: (moved, read) from here on.
    #[cfg(feature = "work")]
    pub fn begin_work(&mut self) {
        (self.moved, self.read) = (0, 0);
    }

    /// Bytes moved by compaction and bytes read since `begin_work`.
    #[cfg(feature = "work")]
    pub fn work(&self) -> (u64, u64) {
        (self.moved, self.read)
    }

    /// Source offset of `data()[0]`.
    pub fn pos(&self) -> u64 {
        self.offset.saturating_add(u64::from(self.start))
    }

    /// Sets the end of the audio range; `None` removes it. `Some(0)` is the limit at offset 0
    /// (nothing more is ever read), distinct from `None`: `limit` stores `end + 1` (0 = no
    /// limit), so `Some(u64::MAX)` behaves as `u64::MAX - 1`.
    pub fn set_limit(&mut self, end: Option<u64>) {
        self.limit = match end {
            None => 0,
            Some(e) => e.saturating_add(1),
        };
    }

    /// The stored limit as an audio-range end.
    fn limit_end(&self) -> Option<u64> {
        (self.limit != 0).then(|| self.limit - 1)
    }

    /// Nothing unread (within the limit) and no more input.
    pub fn at_end(&self) -> bool {
        let at_limit = self.limit_end().is_some_and(|lim| self.pos() >= lim);
        at_limit || (self.start >= self.end && self.eof != 0)
    }

    /// Moves `n` bytes ahead: by seek when the source has one, else by reading and discarding.
    /// False when the input ends first.
    #[optimize(size)]
    pub fn skip(&mut self, n: u64, buf: &mut [u8], src: &mut dyn Source) -> bool {
        let mut left = n;
        let held = u64::from(self.end - self.start.min(self.end));
        let here = left.min(held);
        self.consume(here as usize);
        left -= here;
        if left == 0 {
            return true;
        }
        if src.len().is_some() {
            let target = self
                .offset
                .saturating_add(u64::from(self.end))
                .saturating_add(left);
            if src.seek(target) {
                self.reset_at(target);
                return true;
            }
        }
        // Read and discard.
        while left > 0 {
            if self.start >= self.end {
                if self.eof != 0 {
                    return false;
                }
                self.compact_and_read(buf, src);
                if self.end == 0 {
                    return false;
                }
            }
            let held = u64::from(self.end - self.start);
            let step = left.min(held);
            self.consume(step as usize);
            left -= step;
        }
        true
    }
}
