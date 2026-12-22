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
        let b: [u8; 5] = match self.data.get(first..first + 5) {
            Some(&[b0, b1, b2, b3, b4]) => [b0, b1, b2, b3, b4],
            _ => core::array::from_fn(|i| self.data.get(first + i).copied().unwrap_or(0)),
        };
        let o = (self.bit & 7) as u32;
        let w = (u32::from_be_bytes([b[0], b[1], b[2], b[3]]) << o) | (b[4] as u32 >> (8 - o));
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

/// Big-endian words of `bytes` into `words`, then a zero word; bytes that do not fit are dropped.
pub fn load_words(bytes: &[u8], words: &mut [i32]) {
    let (full, tail) = bytes.as_chunks::<4>();
    let mut last = [0; 4];
    for (l, &b) in last.iter_mut().zip(tail) {
        *l = b;
    }
    for (w, c) in words.iter_mut().zip(full.iter().chain([&last, &[0; 4]])) {
        *w = i32::from_be_bytes(*c);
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

    #[inline(always)]
    pub fn skip(&mut self, n: usize) {
        self.bit += n;
    }

    /// Bit position from the start of the words.
    #[inline(always)]
    pub fn pos(&self) -> usize {
        self.bit
    }
}
