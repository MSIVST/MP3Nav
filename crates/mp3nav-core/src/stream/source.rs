//! Byte sources for the stream API.

/// Where a stream reads its bytes from.
pub trait Source {
    /// Copies the next bytes into the front of `buf`; returns how many (0 = end of input).
    fn read(&mut self, buf: &mut [u8]) -> usize;
    /// Length from the stream base; `None` for a forward-only source.
    fn len(&self) -> Option<u64>;
    /// Whether the source holds no bytes (unknown length counts as not empty).
    fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }
    /// Moves to `pos` from the stream base; false on failure (always false when forward-only).
    fn seek(&mut self, pos: u64) -> bool;
}

/// A seekable source over a byte slice.
pub struct MemorySource<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> MemorySource<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        MemorySource { data, pos: 0 }
    }
}

impl Source for MemorySource<'_> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let rest = self.data.get(self.pos..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        if let (Some(d), Some(s)) = (buf.get_mut(..n), rest.get(..n)) {
            d.copy_from_slice(s);
        }
        self.pos += n;
        n
    }

    fn len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }

    fn seek(&mut self, pos: u64) -> bool {
        match usize::try_from(pos) {
            Ok(p) if p <= self.data.len() => {
                self.pos = p;
                true
            }
            _ => false,
        }
    }
}
