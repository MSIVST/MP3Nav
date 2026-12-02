//! MSB-first bit reader. Bits past the end of the data read as zero.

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
        let mut acc: u64 = 0;
        let first = self.bit >> 3;
        for i in 0..5 {
            let b = self.data.get(first + i).copied().unwrap_or(0);
            acc = (acc << 8) | b as u64;
        }
        // acc holds 40 bits starting at byte `first`; drop the leading consumed bits.
        let shift = 40 - (self.bit & 7) as u32 - n;
        if n == 0 {
            return 0;
        }
        ((acc >> shift) & ((1u64 << n) - 1)) as u32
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
