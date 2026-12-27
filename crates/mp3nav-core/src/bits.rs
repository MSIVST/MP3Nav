//! MSB-first bit readers. Bits past the end of the data read as zero.

#[derive(Clone, Copy)]
pub struct BitReader<'a> {
    data: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, bit: 0 }
    }

    pub fn at(data: &'a [u8], bit: usize) -> Self {
        Self { data, bit }
    }

    /// Next `n` bits (n <= 32) without consuming them.
    pub fn peek(&self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        // The 5 bytes from byte `first` (those past the end read as 0) hold the n bits from bit
        // offset `o` < 8: they are the top n bits of the 32 bits from `o`. One range check
        // covers all 5 bytes when they lie inside the data.
        let first = self.bit >> 3;
        let w40: u64 = match self.data.get(first..first + 5) {
            Some(&[b0, b1, b2, b3, b4]) => {
                ((u32::from_be_bytes([b0, b1, b2, b3]) as u64) << 8) | b4 as u64
            }
            _ => peek_tail(self.data, first),
        };
        let o = (self.bit & 7) as u32;
        let hi = (w40 >> 8) as u32;
        let lo = (w40 & 0xFF) as u32;
        let w = (hi << o) | (lo >> (8 - o));
        w >> (32 - n)
    }

    pub fn read(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.bit += n as usize;
        v
    }

    pub fn skip(&mut self, n: usize) {
        self.bit += n;
    }

    /// Bit position from the start of the data.
    pub fn pos(&self) -> usize {
        self.bit
    }
}

/// Out-of-line end-of-slice fallback for `BitReader::peek`, returning the 5 big-endian bytes in
/// the low 40 bits of a `u64` (registers, no stack slot or `memcpy`).
#[cold]
#[inline(never)]
#[optimize(size)]
fn peek_tail(data: &[u8], first: usize) -> u64 {
    let mut w = 0u64;
    for i in 0..5 {
        w = (w << 8) | data.get(first + i).copied().unwrap_or(0) as u64;
    }
    w
}

/// Big-endian words of `bytes` into `words`, then a zero word; bytes that do not fit are dropped.
pub fn load_words(bytes: &[u8], words: &mut [i32]) {
    let (full, tail) = bytes.as_chunks::<4>();
    let n = full.len().min(words.len());
    if let (Some(dst), Some(src)) = (words.get_mut(..n), full.get(..n)) {
        let (dst2, dst_rem) = dst.as_chunks_mut::<2>();
        let (src2, src_rem) = src.as_chunks::<2>();
        for (d, s) in dst2.iter_mut().zip(src2) {
            d[0] = i32::from_be_bytes(s[0]);
            d[1] = i32::from_be_bytes(s[1]);
        }
        if let (Some(d), Some(s)) = (dst_rem.first_mut(), src_rem.first()) {
            *d = i32::from_be_bytes(*s);
        }
    }
    if let Some(w) = words.get_mut(n) {
        let mut last = [0u8; 4];
        for (l, &b) in last.iter_mut().zip(tail) {
            *l = b;
        }
        *w = i32::from_be_bytes(last);
    }
    if let Some(w) = words.get_mut(n + 1) {
        *w = 0;
    }
}

/// `BitReader` over the words of `load_words`, for the Huffman decoder: two aligned loads for
/// any read, where the byte reader needs five (an unaligned word load faults on the target).
#[derive(Clone, Copy)]
pub struct WordReader<'a> {
    words: &'a [i32],
    bit: usize,
}

impl<'a> WordReader<'a> {
    pub fn at(words: &'a [i32], bit: usize) -> Self {
        Self { words, bit }
    }

    /// Next 32 bits without consuming them.
    #[inline(always)]
    pub fn peek32(&self) -> u32 {
        let i = self.bit >> 5;
        let o = (self.bit & 31) as u32;
        let (a, b) = match self.words.get(i..i + 2) {
            Some(&[a, b]) => (a as u32, b as u32),
            _ => (self.words.get(i).map_or(0, |&a| a as u32), 0),
        };
        (a << o) | (b >> 1 >> (31 - o))
    }

    /// Next `n` bits (1 <= n <= 32) without consuming them.
    #[inline(always)]
    pub fn peek(&self, n: u32) -> u32 {
        self.peek32() >> (32 - n)
    }

    #[inline(always)]
    pub fn read(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.bit += n as usize;
        v
    }

    /// Reads `n` bits (n <= 32), treating bits at or past `stop` as zero and capping `pos` at
    /// `stop` (when `pos < stop`).
    #[optimize(size)]
    pub fn read_bounded(&mut self, stop: usize, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let next = self.bit + n as usize;
        if next <= stop {
            let v = self.peek(n);
            self.bit = next;
            v
        } else {
            self.read_bounded_tail(stop, n)
        }
    }

    #[cold]
    #[inline(never)]
    #[optimize(size)]
    fn read_bounded_tail(&mut self, stop: usize, n: u32) -> u32 {
        let avail = stop.saturating_sub(self.bit);
        let v = if avail > 0 {
            self.peek(avail as u32) << (n - avail as u32)
        } else {
            0
        };
        if self.bit < stop {
            self.bit = stop;
        }
        v
    }

    #[inline(always)]
    pub fn skip(&mut self, n: usize) {
        self.bit += n;
    }

    /// Bit position from the start of the words.
    #[inline(always)]
    pub fn pos(&self) -> usize {
        self.bit
    }

    #[inline(always)]
    pub(crate) fn words(&self) -> &'a [i32] {
        self.words
    }

    #[inline(always)]
    pub(crate) fn set_pos(&mut self, bit: usize) {
        self.bit = bit;
    }
}
