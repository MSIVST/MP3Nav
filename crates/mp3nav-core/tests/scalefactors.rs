mod common;
use common::*;
use mp3nav_core::bits::BitReader;
use mp3nav_core::header::*;
use mp3nav_core::l3::scalefactors::*;
use mp3nav_core::l3::sideinfo::GranuleChannel;
use mp3nav_core::tables::sfb;

/// (version bits, sample-rate index, rate): all nine Layer III sample rates.
const RATES: [(u8, u8, u32); 9] = [
    (3, 0, 44_100),
    (3, 1, 48_000),
    (3, 2, 32_000),
    (2, 0, 22_050),
    (2, 1, 24_000),
    (2, 2, 16_000),
    (0, 0, 11_025),
    (0, 1, 12_000),
    (0, 2, 8_000),
];

/// A parsed Layer III stereo header for version bits `ver` (3 MPEG-1, 2 MPEG-2, 0 MPEG-2.5).
fn hdr(ver: u8, sr: u8) -> Header {
    parse_header([0xFF, 0xE3 | ver << 3, 0x10 | sr << 2, 0x00]).unwrap()
}

fn hdr_rate(rate: u32) -> Header {
    let &(v, s, _) = RATES.iter().find(|r| r.2 == rate).unwrap();
    hdr(v, s)
}

/// MPEG-1 slen1/slen2 by scalefac_compress (SPEC 4.2).
const SLEN1: [u32; 16] = [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4];
const SLEN2: [u32; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3];

/// Deterministic xorshift values of `bits` bits.
struct Rng(u32);
impl Rng {
    fn val(&mut self, bits: u32) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 & ((1u32 << bits) - 1)) as u8
    }
}

fn gc_long(sfc: u16) -> GranuleChannel {
    GranuleChannel {
        scalefac_compress: sfc,
        ..Default::default()
    }
}

fn gc_short(sfc: u16, mixed: bool) -> GranuleChannel {
    GranuleChannel {
        scalefac_compress: sfc,
        window_switching: true,
        block_type: 2,
        mixed_block: mixed,
        ..Default::default()
    }
}

/// Bits placed before the scalefactors (unaligned start) and after them (must not be consumed).
const LEAD: u32 = 3;
fn start(w: &mut BitWriter) {
    w.put(0b101, LEAD);
}
fn finish(w: &mut BitWriter) {
    w.put(0xA5C3, 16);
}

#[test]
fn sfb_tables_shape() {
    for &(v, s, rate) in &RATES {
        let h = hdr(v, s);
        assert_eq!(h.sample_rate, rate);
        let l = sfb::long(&h);
        assert_eq!((l[0], l[22]), (0, 576), "{rate}");
        assert!(l.windows(2).all(|w| w[0] < w[1]), "{rate}: {l:?}");
        let sh = sfb::short(&h);
        assert_eq!((sh[0], sh[13]), (0, 192), "{rate}");
        assert!(sh.windows(2).all(|w| w[0] < w[1]), "{rate}: {sh:?}");
    }
}

#[test]
fn mpeg1_44k_long() {
    assert_eq!(
        sfb::long(&hdr_rate(44_100)),
        &[
            0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342,
            418, 576
        ]
    );
}

#[test]
fn mpeg1_44k_short() {
    assert_eq!(
        sfb::short(&hdr_rate(44_100)),
        &[0, 4, 8, 12, 16, 22, 30, 40, 52, 66, 84, 106, 136, 192]
    );
}

/// Each rate selects its own table: anchor values where the ISO tables of neighbouring rates differ.
#[test]
fn sfb_each_rate_selects_its_table() {
    let l = |r| sfb::long(&hdr_rate(r));
    let s = |r| sfb::short(&hdr_rate(r));
    assert_eq!((l(48_000)[9], s(48_000)[6]), (42, 28));
    assert_eq!((l(32_000)[21], s(32_000)[12]), (550, 180));
    assert_eq!((l(22_050)[12], s(22_050)[5]), (116, 24));
    assert_eq!((l(24_000)[12], s(24_000)[11]), (114, 136));
    assert_eq!((l(16_000)[12], s(16_000)[5]), (116, 26));
    assert_eq!(
        (l(8_000)[1], l(8_000)[17], s(8_000)[1], s(8_000)[9]),
        (12, 566, 8, 160)
    );
    for r in [11_025, 12_000] {
        assert_eq!(l(r), l(22_050), "{r}");
        assert_eq!(s(r), s(16_000), "{r}");
    }
}

#[test]
fn lsf_partitions_sum() {
    for (row, blocks) in sfb::NR_OF_SFB.iter().enumerate() {
        let sum = |b: usize| blocks[b].iter().map(|&n| n as u32).sum::<u32>();
        assert_eq!(sum(0), 21, "long row {row}");
        assert_eq!(sum(1), 36, "short row {row}");
        assert_eq!(sum(2), 33, "mixed row {row}");
    }
}

#[test]
fn mpeg1_long_roundtrip() {
    // scalefac_compress 12: slen1 = 3 for bands 0-10, slen2 = 2 for bands 11-20.
    let want: Vec<u8> = (0..21u8)
        .map(|b| {
            if b < 11 {
                (b * 5 + 3) % 8
            } else {
                (b * 3 + 1) % 4
            }
        })
        .collect();
    let mut w = BitWriter::new();
    start(&mut w);
    for (b, &v) in want.iter().enumerate() {
        w.put(v as u32, if b < 11 { 3 } else { 2 });
    }
    finish(&mut w);
    let mut br = BitReader::at(w.bytes(), LEAD as usize);
    let sf = read_mpeg1(
        &mut br,
        &gc_long(12),
        &[false; 4],
        0,
        &Scalefactors::default(),
    );
    assert_eq!(&sf.l[..21], &want[..]);
    assert_eq!(sf.l[21], 0);
    assert_eq!(sf.s, [[0; 3]; 13]);
    assert_eq!(br.pos(), LEAD as usize + 11 * 3 + 10 * 2);
    assert!(!sf.preflag);
    assert_eq!(sf.illegal_l, [7; 22]);
    assert_eq!(sf.illegal_s, [[7; 3]; 13]);
}

/// Every scalefac_compress value uses the SPEC 4.2 slen pair; preflag comes from the side info.
#[test]
fn mpeg1_long_every_scalefac_compress() {
    let mut rng = Rng(0x1234_5678);
    for sfc in 0..16usize {
        let (s1, s2) = (SLEN1[sfc], SLEN2[sfc]);
        let want: Vec<u8> = (0..21)
            .map(|b| rng.val(if b < 11 { s1 } else { s2 }))
            .collect();
        let mut w = BitWriter::new();
        start(&mut w);
        for (b, &v) in want.iter().enumerate() {
            w.put(v as u32, if b < 11 { s1 } else { s2 });
        }
        finish(&mut w);
        let mut gc = gc_long(sfc as u16);
        gc.preflag = sfc % 2 == 1;
        let mut br = BitReader::at(w.bytes(), LEAD as usize);
        let sf = read_mpeg1(&mut br, &gc, &[false; 4], 0, &Scalefactors::default());
        assert_eq!(&sf.l[..21], &want[..], "sfc {sfc}");
        assert_eq!(sf.l[21], 0, "sfc {sfc}");
        assert_eq!(
            br.pos(),
            LEAD as usize + 11 * s1 as usize + 10 * s2 as usize,
            "sfc {sfc}"
        );
        assert_eq!(sf.preflag, gc.preflag, "sfc {sfc}");
    }
}

#[test]
fn mpeg1_scfsi_reuses_granule0() {
    const GROUPS: [std::ops::Range<usize>; 4] = [0..6, 6..11, 11..16, 16..21];
    // Granule 0 values no 4-bit field can hold, so a copied band is distinguishable from a read one.
    let prev = Scalefactors {
        l: std::array::from_fn(|b| 100 + b as u8),
        ..Default::default()
    };
    let mut rng = Rng(0xDEAD_BEEF);
    // scalefac_compress 15: slen1 = 4, slen2 = 3.
    let mut gc = gc_long(15);
    gc.preflag = true;
    for mask in 0..16u32 {
        let scfsi = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0];
        let mut want = prev.l;
        want[21] = 0;
        let mut bits = 0;
        let mut w = BitWriter::new();
        start(&mut w);
        for (g, range) in GROUPS.iter().enumerate() {
            if scfsi[g] {
                continue; // nothing transmitted for this group
            }
            let n = if g < 2 { 4 } else { 3 };
            for b in range.clone() {
                want[b] = rng.val(n);
                w.put(want[b] as u32, n);
                bits += n as usize;
            }
        }
        finish(&mut w);
        let mut br = BitReader::at(w.bytes(), LEAD as usize);
        let sf = read_mpeg1(&mut br, &gc, &scfsi, 1, &prev);
        assert_eq!(sf.l, want, "scfsi {scfsi:?}");
        assert_eq!(br.pos(), LEAD as usize + bits, "scfsi {scfsi:?}");
        assert!(sf.preflag, "preflag is per granule, not copied");

        // Granule 0 ignores scfsi and reads every group.
        let mut w = BitWriter::new();
        start(&mut w);
        let want0: Vec<u8> = (0..21)
            .map(|b| rng.val(if b < 11 { 4 } else { 3 }))
            .collect();
        for (b, &v) in want0.iter().enumerate() {
            w.put(v as u32, if b < 11 { 4 } else { 3 });
        }
        finish(&mut w);
        let mut br = BitReader::at(w.bytes(), LEAD as usize);
        let sf = read_mpeg1(&mut br, &gc, &scfsi, 0, &prev);
        assert_eq!(&sf.l[..21], &want0[..], "gr 0, scfsi {scfsi:?}");
        assert_eq!(
            br.pos(),
            LEAD as usize + 11 * 4 + 10 * 3,
            "gr 0, scfsi {scfsi:?}"
        );
    }
}

#[test]
fn mpeg1_short_and_mixed_roundtrip() {
    let prev = Scalefactors {
        l: [99; 22],
        s: [[99; 3]; 13],
        ..Default::default()
    };
    let mut rng = Rng(0x0BAD_F00D);
    // Granule 1 with every scfsi bit set: short blocks ignore scfsi.
    for (sfc, mixed) in [(15u16, false), (11, true), (8, false), (4, true)] {
        let (s1, s2) = (SLEN1[sfc as usize], SLEN2[sfc as usize]);
        let mut want_l = [0u8; 22];
        let mut want_s = [[0u8; 3]; 13];
        let mut w = BitWriter::new();
        start(&mut w);
        let mut bits = 0usize;
        let first = if mixed {
            for v in want_l.iter_mut().take(8) {
                *v = rng.val(s1);
                w.put(*v as u32, s1);
                bits += s1 as usize;
            }
            3
        } else {
            0
        };
        for (sfb, wins) in want_s.iter_mut().enumerate().take(12).skip(first) {
            let n = if sfb < 6 { s1 } else { s2 };
            for v in wins.iter_mut() {
                *v = rng.val(n);
                w.put(*v as u32, n);
                bits += n as usize;
            }
        }
        finish(&mut w);
        let mut br = BitReader::at(w.bytes(), LEAD as usize);
        let sf = read_mpeg1(&mut br, &gc_short(sfc, mixed), &[true; 4], 1, &prev);
        let tag = format!("sfc {sfc} mixed {mixed}");
        assert_eq!(sf.l, want_l, "{tag}");
        assert_eq!(sf.s, want_s, "{tag}");
        let expect_bits = if mixed {
            17 * s1 + 18 * s2
        } else {
            18 * (s1 + s2)
        };
        assert_eq!(bits, expect_bits as usize, "{tag}");
        assert_eq!(br.pos(), LEAD as usize + bits, "{tag}");
        assert_eq!(sf.illegal_l, [7; 22], "{tag}");
        assert_eq!(sf.illegal_s, [[7; 3]; 13], "{tag}");
    }
}

/// ISO 13818-3 nr_of_sfb_block[row][block][partition]; block 0 long, 1 short, 2 mixed.
const ISO_NR_OF_SFB: [[[usize; 4]; 3]; 6] = [
    [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
    [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
    [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
    [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
    [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]],
    [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]],
];

/// (scalefac_compress, intensity_right, nr_of_sfb row, slen per partition, preflag), worked out by
/// hand from the 13818-3 2.4.3.2 formulas: one case inside each row, plus the row edges.
const LSF_CASES: [(u16, bool, usize, [u32; 4], bool); 11] = [
    (377, false, 0, [4, 3, 2, 1], false),
    (399, false, 0, [4, 4, 3, 3], false),
    (477, false, 1, [3, 4, 1, 0], false),
    (499, false, 1, [4, 4, 3, 0], false),
    (500, false, 2, [0, 0, 0, 0], true),
    (511, false, 2, [3, 2, 0, 0], true),
    (355, true, 3, [4, 5, 3, 0], false),
    (359, true, 3, [4, 5, 5, 0], false),
    (474, true, 4, [3, 2, 1, 0], false),
    (487, true, 4, [3, 3, 3, 0], false),
    (509, true, 5, [3, 1, 0, 0], false), // no preflag on the intensity path
];

#[derive(Clone, Copy)]
enum Slot {
    L(usize),
    S(usize, usize),
}

/// Transmission order: long bands, then short bands with the three windows of each band in turn.
fn slots(block: usize) -> Vec<Slot> {
    let short = |from: usize| (from..12).flat_map(|sfb| (0..3).map(move |w| Slot::S(sfb, w)));
    match block {
        0 => (0..21).map(Slot::L).collect(),
        1 => short(0).collect(),
        _ => (0..6).map(Slot::L).chain(short(3)).collect(),
    }
}

#[test]
fn lsf_roundtrip_each_partition_row() {
    let mut rng = Rng(0x5EED_1234);
    for &(sfc, ist, row, slen, preflag) in &LSF_CASES {
        for (block, counts) in ISO_NR_OF_SFB[row].iter().enumerate() {
            let gc = if block == 0 {
                gc_long(sfc)
            } else {
                gc_short(sfc, block == 2)
            };
            let mut want_l = [0u8; 22];
            let mut want_s = [[0u8; 3]; 13];
            let mut ill_l = [0u8; 22];
            let mut ill_s = [[0u8; 3]; 13];
            let mut w = BitWriter::new();
            start(&mut w);
            let mut order = slots(block).into_iter();
            let mut bits = 0usize;
            for (&count, &n) in counts.iter().zip(&slen) {
                for _ in 0..count {
                    let v = rng.val(n);
                    w.put(v as u32, n);
                    bits += n as usize;
                    match order.next().unwrap() {
                        Slot::L(b) => (want_l[b], ill_l[b]) = (v, ((1u32 << n) - 1) as u8),
                        Slot::S(b, win) => {
                            (want_s[b][win], ill_s[b][win]) = (v, ((1u32 << n) - 1) as u8)
                        }
                    }
                }
            }
            assert!(order.next().is_none());
            // Bands 21 (long) and 12 (short) carry no scalefactor; their illegal position
            // repeats the band below.
            if block == 0 {
                ill_l[21] = ill_l[20];
            } else {
                ill_s[12] = ill_s[11];
            }
            finish(&mut w);
            let mut br = BitReader::at(w.bytes(), LEAD as usize);
            let sf = read_lsf(&mut br, &gc, ist);
            let tag = format!("sfc {sfc} ist {ist} row {row} block {block}");
            assert_eq!(sf.l, want_l, "{tag}");
            assert_eq!(sf.s, want_s, "{tag}");
            assert_eq!(sf.illegal_l, ill_l, "{tag}");
            assert_eq!(sf.illegal_s, ill_s, "{tag}");
            assert_eq!(sf.preflag, preflag, "{tag}");
            assert_eq!(br.pos(), LEAD as usize + bits, "{tag}");
        }
    }
}

#[test]
fn lsf_intensity_illegal_values() {
    let zeros = [0u8; 64];
    // scalefac_compress 355, intensity right channel: row 3, slen 4, 5, 3, 0.
    // Long partitions 7, 7, 7 bands -> illegal 15, 31, 7 (band 21 repeats band 20).
    let sf = read_lsf(&mut BitReader::new(&zeros), &gc_long(355), true);
    let mut want = [0u8; 22];
    want[..7].fill(15);
    want[7..14].fill(31);
    want[14..].fill(7);
    assert_eq!(sf.illegal_l, want);
    // Short partitions 12, 12, 12 (4 bands each) -> 15, 31, 7 (band 12 repeats band 11).
    let sf = read_lsf(&mut BitReader::new(&zeros), &gc_short(355, false), true);
    let mut want = [[0u8; 3]; 13];
    want[..4].fill([15; 3]);
    want[4..8].fill([31; 3]);
    want[8..].fill([7; 3]);
    assert_eq!(sf.illegal_s, want);
    // The same scalefac_compress without intensity: row 0, slen 4, 2, 0, 3 over 6, 5, 5, 5 bands.
    let sf = read_lsf(&mut BitReader::new(&zeros), &gc_long(355), false);
    let mut want = [0u8; 22];
    want[..6].fill(15);
    want[6..11].fill(3);
    want[11..16].fill(0);
    want[16..].fill(7);
    assert_eq!(sf.illegal_l, want);
}
