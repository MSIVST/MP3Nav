//! Layer III Huffman decoding (ISO/IEC 11172-3 2.4.1.7, 2.4.2.7, Annex B; SPEC 4.2 and 7).
mod common;
use common::*;
use mp3nav_core::bits::{BitReader, WordReader, load_words};
use mp3nav_core::header::*;
use mp3nav_core::l3::huffman::decode;
use mp3nav_core::l3::sideinfo::GranuleChannel;
use mp3nav_core::tables::huffman::{COUNT1_A, codes, linbits};

/// The big_values tables 0-31 that exist (11172-3 Annex B has no tables 4 and 14).
fn tables() -> impl Iterator<Item = u8> {
    (0..=31u8).filter(|&t| t != 4 && t != 14)
}

/// A parsed Layer III stereo header for version bits `ver` (3 MPEG-1, 2 MPEG-2, 0 MPEG-2.5).
fn hdr(ver: u8, sr: u8) -> Header {
    parse_header([0xFF, 0xE3 | ver << 3, 0x10 | sr << 2, 0x00]).unwrap()
}

/// Deterministic xorshift.
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    /// A value of magnitude `mag` from a table with `lb` linbits, with a random sign. With
    /// linbits, 15 becomes 15 + 0..=2^lb - 1, the largest escape a quarter of the time.
    fn value(&mut self, mag: u8, lb: u32) -> i32 {
        let mut v = mag as i32;
        if v == 15 && lb > 0 {
            let top = (1u32 << lb) - 1;
            v += if self.below(4) == 0 {
                top
            } else {
                self.below(top + 1)
            } as i32;
        }
        if self.below(2) == 0 { -v } else { v }
    }
}

/// `bytes` as the decoder's Huffman reader takes them.
fn words(bytes: &[u8]) -> Vec<i32> {
    let mut w = vec![-1; bytes.len() / 4 + 2];
    load_words(bytes, &mut w);
    w
}

/// Bits placed before the spectral data, so decoding starts unaligned.
const LEAD: usize = 3;

/// Encoder for the 11172-3 2.4.1.7 big_values and count1 syntax, built from `codes()` and
/// `COUNT1_A`: codeword, then per value its linbits (if 15 and the table has linbits) and its
/// sign (if non-zero).
struct Enc {
    w: BitWriter,
    /// Bit position after the last pair or quad.
    end: usize,
    /// Next line to encode.
    line: usize,
    /// Expected lines; count1 values past line 575 are dropped.
    want: [i32; 576],
    /// (first line, bit position after it) of every pair and quad, in stream order.
    units: Vec<(usize, usize)>,
}

impl Enc {
    fn new() -> Self {
        let mut w = BitWriter::new();
        w.put(0b101, LEAD as u32);
        Enc {
            w,
            end: LEAD,
            line: 0,
            want: [0; 576],
            units: Vec::new(),
        }
    }

    fn put(&mut self, value: u32, nbits: u32) {
        self.w.put(value, nbits);
        self.end += nbits as usize;
    }

    fn tail(&mut self, v: i32, lb: u32) {
        let a = v.unsigned_abs();
        if lb > 0 && a >= 15 {
            self.put(a - 15, lb);
        }
        if a != 0 {
            self.put((v < 0) as u32, 1);
        }
    }

    fn pair(&mut self, t: u8, x: i32, y: i32) {
        let key = (
            x.unsigned_abs().min(15) as u8,
            y.unsigned_abs().min(15) as u8,
        );
        // codes() is sorted by (x, y).
        match codes(t).binary_search_by_key(&key, |c| (c.2, c.3)) {
            Ok(i) => {
                let (code, len, _, _) = codes(t)[i];
                self.put(code, len as u32);
            }
            Err(_) => assert_eq!((t, key), (0, (0, 0)), "no codeword"),
        }
        let lb = linbits(t) as u32;
        self.tail(x, lb);
        self.tail(y, lb);
        self.want[self.line] = x;
        self.want[self.line + 1] = y;
        self.units.push((self.line, self.end));
        self.line += 2;
    }

    fn quad(&mut self, table_b: bool, q: [i32; 4]) {
        let vwxy = q.iter().fold(0u8, |a, &v| a << 1 | (v != 0) as u8);
        if table_b {
            self.put(15 - vwxy as u32, 4);
        } else {
            let &(code, len, _) = COUNT1_A.iter().find(|c| c.2 == vwxy).unwrap();
            self.put(code as u32, len as u32);
        }
        for (k, &v) in q.iter().enumerate() {
            if v != 0 {
                self.put((v < 0) as u32, 1);
            }
            if let Some(w) = self.want.get_mut(self.line + k) {
                *w = v;
            }
        }
        self.units.push((self.line, self.end));
        self.line += 4;
    }

    /// Bits after the data that decoding must not consume.
    fn trail(&mut self) {
        self.w.put(0xA5C3, 16);
    }
}

/// Random values for `gc`, whose region1 and region2 start at `starts`: the big_values pairs, then
/// count1 quads up to line 576 (half the time) or a random number of them.
fn encode(rng: &mut Rng, gc: &GranuleChannel, starts: [usize; 2]) -> Enc {
    let big = 2 * gc.big_values as usize;
    let ends = [starts[0].min(big), starts[1].min(big), big];
    let mut e = Enc::new();
    for (&t, &end) in gc.table_select.iter().zip(&ends) {
        let c = codes(t);
        let lb = linbits(t) as u32;
        while e.line < end {
            let (x, y) = match c.len() {
                0 => (0, 0),
                n => {
                    let s = c[rng.below(n as u32) as usize];
                    (s.2, s.3)
                }
            };
            let (x, y) = (rng.value(x, lb), rng.value(y, lb));
            e.pair(t, x, y);
        }
    }
    let room = (576 - big).div_ceil(4);
    let quads = if rng.below(2) == 0 {
        room
    } else {
        rng.below(room as u32 + 1) as usize
    };
    for _ in 0..quads {
        let q = [0; 4].map(|_: i32| [0, 1, -1][rng.below(3) as usize]);
        e.quad(gc.count1table_select, q);
    }
    e.trail();
    e
}

/// A block shape and its region1/region2 starts, worked out by hand from the band tables
/// (11172-3 2.4.2.7; SPEC 4.2).
struct Shape {
    name: &'static str,
    ver: u8,
    sr: u8,
    ws: bool,
    bt: u8,
    mixed: bool,
    r0: u8,
    r1: u8,
    starts: [usize; 2],
}

#[rustfmt::skip]
const SHAPES: [Shape; 9] = [
    // 44.1 kHz long blocks: region1 at long band 8 (line 36), region2 at band 16 (line 162).
    Shape { name: "44k long", ver: 3, sr: 0, ws: false, bt: 0, mixed: false, r0: 7, r1: 7, starts: [36, 162] },
    // Pure short blocks: region1 at 3 x short band 3 = 36 (long band 9 would be 44); no region2.
    Shape { name: "44k short", ver: 3, sr: 0, ws: true, bt: 2, mixed: false, r0: 8, r1: 12, starts: [36, 576] },
    // Mixed and start blocks: implied counts 7 and 13, so long band 8 (36) and band 22 (576).
    Shape { name: "44k mixed", ver: 3, sr: 0, ws: true, bt: 2, mixed: true, r0: 7, r1: 13, starts: [36, 576] },
    Shape { name: "44k start", ver: 3, sr: 0, ws: true, bt: 1, mixed: false, r0: 7, r1: 13, starts: [36, 576] },
    // 22.05 kHz long, region0_count 3, region1_count 5: long bands 4 (24) and 10 (80).
    Shape { name: "22k long", ver: 2, sr: 0, ws: false, bt: 0, mixed: false, r0: 3, r1: 5, starts: [24, 80] },
    // 8 kHz pure short: 3 x short band 3 = 72 (long band 9 would be 132).
    Shape { name: "8k short", ver: 0, sr: 2, ws: true, bt: 2, mixed: false, r0: 8, r1: 12, starts: [72, 576] },
    // 8 kHz long, region0_count 0, region1_count 0: long bands 1 (12) and 2 (24).
    Shape { name: "8k long", ver: 0, sr: 2, ws: false, bt: 0, mixed: false, r0: 0, r1: 0, starts: [12, 24] },
    // LSF mixed blocks (R7a, R12b): region1 after the first 8 bands of the mixed layout (6 long
    // bands, then short sfb 3 in windows 0 and 1), not long band 8 (54 at 22.05 kHz, 108 at
    // 8 kHz). 22.05 kHz: 6 x 6 + 2 x 6 = 48. 8 kHz: 6 x 12 + 2 x 12 = 96.
    Shape { name: "22k mixed", ver: 2, sr: 0, ws: true, bt: 2, mixed: true, r0: 7, r1: 13, starts: [48, 576] },
    Shape { name: "8k mixed", ver: 0, sr: 2, ws: true, bt: 2, mixed: true, r0: 7, r1: 13, starts: [96, 576] },
];

/// Every shape, with every table in all three regions plus three mixed `table_select`
/// triples, `big_values` 0, 1, 100 and 288, and both count1 tables (R3). Same streams for the
/// same seed.
fn each_case(mut f: impl FnMut(&str, &Header, &GranuleChannel, &Enc)) {
    let mut rng = Rng(0x2545_F491);
    let mut triples: Vec<[u8; 3]> = tables().map(|t| [t; 3]).collect();
    triples.extend([[1, 13, 24], [31, 0, 16], [9, 23, 2]]);
    for s in &SHAPES {
        let h = hdr(s.ver, s.sr);
        for &ts in &triples {
            for bv in [0u16, 1, 100, 288] {
                for c1b in [false, true] {
                    let gc = GranuleChannel {
                        big_values: bv,
                        table_select: ts,
                        region0_count: s.r0,
                        region1_count: s.r1,
                        window_switching: s.ws,
                        block_type: s.bt,
                        mixed_block: s.mixed,
                        count1table_select: c1b,
                        ..Default::default()
                    };
                    let e = encode(&mut rng, &gc, s.starts);
                    let c1 = if c1b { "B" } else { "A" };
                    f(
                        &format!("{}, tables {ts:?}, big_values {bv}, count1 {c1}", s.name),
                        &h,
                        &gc,
                        &e,
                    );
                }
            }
        }
    }
}

fn check_lines(label: &str, got: &[i32; 576], want: &[i32; 576]) {
    if let Some(i) = (0..576).find(|&i| got[i] != want[i]) {
        panic!("{label}: line {i} is {}, want {}", got[i], want[i]);
    }
}

#[test]
fn tables_prefix_free() {
    for t in tables() {
        let c = codes(t);
        assert_eq!(c.is_empty(), t == 0, "table {t}");
        let mut kraft = 0u64;
        for &(code, len, _, _) in c {
            assert!(
                (1..=32).contains(&len) && (code as u64) < 1 << len,
                "table {t}: {code:b}/{len}"
            );
            kraft += 1 << (32 - len);
        }
        assert!(kraft <= 1 << 32, "table {t}: Kraft sum above 1");
        for (i, a) in c.iter().enumerate() {
            for b in &c[i + 1..] {
                let (s, l) = if a.1 <= b.1 { (a, b) } else { (b, a) };
                assert_ne!(
                    l.0 >> (l.1 - s.1),
                    s.0,
                    "table {t}: {s:?} is a prefix of {l:?}"
                );
            }
        }
    }
}

#[test]
fn table1_codes() {
    let c = codes(1);
    for e in [
        (0b1, 1, 0, 0),
        (0b001, 3, 0, 1),
        (0b01, 2, 1, 0),
        (0b000, 3, 1, 1),
    ] {
        assert!(c.contains(&e), "{e:?} not in {c:?}");
    }
}

#[test]
fn linbits_values() {
    for t in 0..16 {
        assert_eq!(linbits(t), 0, "table {t}");
    }
    let want = [1, 2, 3, 4, 6, 8, 10, 13, 4, 5, 6, 7, 8, 9, 11, 13];
    for (t, &lb) in (16..32).zip(&want) {
        assert_eq!(linbits(t), lb, "table {t}");
    }
}

#[test]
fn count1_b_is_inverted_4bit() {
    // Every vwxy value once, as the 4-bit code 15 - vwxy, with a sign bit per non-zero value
    // (alternating, so both signs occur). Count1 table B is selected and big_values is 0.
    let mut w = BitWriter::new();
    let mut bits = 0;
    let mut want = [0; 576];
    let mut neg = false;
    for vwxy in 0..16u32 {
        w.put(15 - vwxy, 4);
        bits += 4;
        for k in 0..4 {
            if vwxy & (8 >> k) != 0 {
                w.put(neg as u32, 1);
                bits += 1;
                want[4 * vwxy as usize + k] = if neg { -1 } else { 1 };
                neg = !neg;
            }
        }
    }
    w.put(0xA5C3, 16);
    let gc = GranuleChannel {
        count1table_select: true,
        ..Default::default()
    };
    let mut is = [0x5A5A_5A5A; 576];
    let words = words(w.bytes());
    let mut br = WordReader::at(&words, 0);
    let n = decode(&mut br, bits, &gc, &hdr(3, 0), &mut is);
    assert_eq!((n, br.pos()), (64, bits));
    check_lines("count1 B", &is, &want);
}

#[test]
fn roundtrip_all_tables() {
    let mut cases = 0;
    each_case(|label, h, gc, e| {
        let mut is = [0x5A5A_5A5A; 576];
        let words = words(e.w.bytes());
        let mut br = WordReader::at(&words, LEAD);
        let n = decode(&mut br, e.end, gc, h, &mut is);
        assert_eq!(br.pos(), e.end, "{label}: bit position");
        assert_eq!(n, e.line.min(576), "{label}: returned line");
        check_lines(label, &is, &e.want);
        cases += 1;
    });
    assert_eq!(cases, SHAPES.len() * 33 * 4 * 2);
}

#[test]
fn huffman_stops_at_end_bit() {
    let (mut cut_big, mut cut_count1) = (0, 0);
    each_case(|label, h, gc, e| {
        if e.end < LEAD + 7 {
            return; // fewer than 7 bits of data
        }
        let end = e.end - 7;
        // The first pair or quad that needs a bit past `end` is not decoded, nor anything after.
        let k = e.units.iter().position(|u| u.1 > end).unwrap();
        let (cut, pos) = (e.units[k].0, if k == 0 { LEAD } else { e.units[k - 1].1 });
        let mut want = e.want;
        want.iter_mut().skip(cut).for_each(|v| *v = 0);
        let mut is = [0x5A5A_5A5A; 576];
        let words = words(e.w.bytes());
        let mut br = WordReader::at(&words, LEAD);
        let n = decode(&mut br, end, gc, h, &mut is);
        assert!(
            br.pos() <= end,
            "{label}: read to bit {} past end {end}",
            br.pos()
        );
        assert_eq!(br.pos(), pos, "{label}: bit position");
        assert_eq!(n, cut, "{label}: returned line");
        check_lines(label, &is, &want);
        if cut < 2 * gc.big_values as usize {
            cut_big += 1;
        } else {
            cut_count1 += 1;
        }
    });
    assert!(
        cut_big > 100 && cut_count1 > 100,
        "{cut_big} cuts in big_values, {cut_count1} in count1"
    );
}

#[test]
fn regions_past_576_clamped() {
    let h = hdr(3, 0);
    let mut rng = Rng(0x0BAD_5EED);
    // region0_count 15 and region1_count 7 with big_values 288: region1 starts at long band 16
    // (line 162); region2 would start at band 24, past the 23 band starts, so at 576.
    for ts in [[1, 13, 24], [24, 1, 1]] {
        for c1b in [false, true] {
            let gc = GranuleChannel {
                big_values: 288,
                table_select: ts,
                region0_count: 15,
                region1_count: 7,
                count1table_select: c1b,
                ..Default::default()
            };
            let e = encode(&mut rng, &gc, [162, 576]);
            let mut is = [0x5A5A_5A5A; 576];
            let words = words(e.w.bytes());
            let mut br = WordReader::at(&words, LEAD);
            let n = decode(&mut br, e.end, &gc, &h, &mut is);
            assert_eq!((n, br.pos()), (576, e.end), "tables {ts:?}");
            check_lines(&format!("tables {ts:?}"), &is, &e.want);
        }
    }
    // Damaged side info over random bits: any table (4 and 14 included), any block shape,
    // big_values up to 511, any end.
    for k in 0..300 {
        let data: Vec<u8> = (0..400).map(|_| rng.next() as u8).collect();
        let gc = GranuleChannel {
            big_values: [288, 511][k % 2],
            table_select: [0; 3].map(|_: u8| rng.below(32) as u8),
            region0_count: 15,
            region1_count: 7,
            window_switching: rng.below(2) == 1,
            block_type: rng.below(4) as u8,
            mixed_block: rng.below(2) == 1,
            count1table_select: rng.below(2) == 1,
            ..Default::default()
        };
        let end = rng.below(data.len() as u32 * 8 + 1) as usize;
        let mut is = [0x5A5A_5A5A; 576];
        let words = words(&data);
        let mut br = WordReader::at(&words, 0);
        let n = decode(&mut br, end, &gc, &h, &mut is);
        assert!(
            n <= 576 && br.pos() <= end,
            "case {k}: returned {n}, bit {} of end {end}",
            br.pos()
        );
        assert!(
            is[n..].iter().all(|&v| v == 0),
            "case {k}: lines from {n} not zero"
        );
        assert!(
            is.iter().all(|v| v.abs() <= 8206),
            "case {k}: value above 15 + 2^13 - 1"
        );
    }
}

/// The word reader reads what the byte reader does, at every offset and width, for data of every
/// length mod 4, up to and past its end.
#[test]
fn word_reader_matches_bit_reader() {
    let mut rng = Rng(0x00C0_FFEE);
    for len in 0..13usize {
        let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        let words = words(&data);
        for bit in 0..8 * len + 70 {
            for n in 1..=32 {
                let (mut w, mut b) = (WordReader::at(&words, bit), BitReader::at(&data, bit));
                assert_eq!(w.read(n), b.read(n), "{len} bytes, bit {bit}, {n} bits");
                assert_eq!(w.pos(), b.pos());
            }
        }
    }
    // Bytes past a full buffer are dropped.
    let mut short = [0; 1];
    load_words(&[1, 2, 3, 4, 5, 6, 7, 8], &mut short);
    assert_eq!(short, [0x0102_0304]);
}
