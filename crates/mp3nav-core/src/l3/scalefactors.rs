//! Layer III scalefactors (ISO/IEC 11172-3 2.4.1.7, 2.4.2.7; 13818-3 2.4.3.2 for LSF).
use crate::bits::BitReader;
use crate::l3::sideinfo::GranuleChannel;
use crate::tables::sfb::NR_OF_SFB;

#[derive(Clone, Copy, Default)]
pub struct Scalefactors {
    /// Long-block scalefactors by band; band 21 has none and stays 0.
    pub l: [u8; 22],
    /// Short-block scalefactors by `[band][window]`; band 12 has none and stays 0.
    pub s: [[u8; 3]; 13],
    pub preflag: bool,
    /// Illegal intensity position by band: 7 for MPEG-1, 2^slen - 1 of the band's partition for
    /// LSF. Bands 21 (long) and 12 (short) carry no scalefactor and repeat the band below.
    pub illegal_l: [u8; 22],
    pub illegal_s: [[u8; 3]; 13],
}

/// Long-block pre-emphasis by band, applied when `preflag` is set (SPEC 4.2; band 21: 0).
pub const PRETAB: [u8; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// MPEG-1 slen1 (bands 0-10 long, 0-5 short) and slen2 (the rest) by `scalefac_compress`.
const SLEN1: [u8; 16] = [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4];
const SLEN2: [u8; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3];

fn short_blocks(gc: &GranuleChannel) -> bool {
    gc.window_switching && gc.block_type == 2
}

/// MPEG-1 scalefactors of one granule and channel. `prev` holds granule 0 of the same channel;
/// in granule 1 of a long-block granule, each `scfsi` group set reuses `prev` and reads nothing.
pub fn read_mpeg1(
    br: &mut BitReader,
    gc: &GranuleChannel,
    scfsi: &[bool; 4],
    gr: usize,
    prev: &Scalefactors,
) -> Scalefactors {
    let c = (gc.scalefac_compress & 15) as usize;
    let (slen1, slen2) = (SLEN1[c] as u32, SLEN2[c] as u32);
    let mut sf = Scalefactors {
        preflag: gc.preflag,
        illegal_l: [7; 22],
        illegal_s: [[7; 3]; 13],
        ..Default::default()
    };
    if short_blocks(gc) {
        // Mixed: long bands 0-7, then short bands 3-11; else short bands 0-11.
        let first = if gc.mixed_block {
            for v in sf.l.iter_mut().take(8) {
                *v = br.read(slen1) as u8;
            }
            3
        } else {
            0
        };
        for (sfb, win) in sf.s.iter_mut().enumerate().take(12).skip(first) {
            let n = if sfb < 6 { slen1 } else { slen2 };
            for v in win.iter_mut() {
                *v = br.read(n) as u8;
            }
        }
    } else {
        for (b, (v, &p)) in sf.l.iter_mut().zip(prev.l.iter()).take(21).enumerate() {
            // scfsi band groups 0-5, 6-10, 11-15, 16-20.
            let g = match b {
                0..=5 => 0,
                6..=10 => 1,
                11..=15 => 2,
                _ => 3,
            };
            *v = if gr != 0 && scfsi[g] {
                p
            } else {
                br.read(if g < 2 { slen1 } else { slen2 }) as u8
            };
        }
    }
    sf
}

/// MPEG-2/2.5 scalefactors (13818-3 2.4.3.2). `intensity_right`: this is the right channel of
/// an intensity-stereo frame, which selects the partition rows 3-5 from `scalefac_compress / 2`.
pub fn read_lsf(br: &mut BitReader, gc: &GranuleChannel, intensity_right: bool) -> Scalefactors {
    let c = (gc.scalefac_compress & 0x1FF) as u32;
    // (nr_of_sfb row, slen per partition, preflag)
    let (rows, slen, preflag) = if intensity_right {
        let c = c >> 1;
        if c < 180 {
            (
                &NR_OF_SFB[3],
                [c / 36, (c % 36) / 6, (c % 36) % 6, 0],
                false,
            )
        } else if c < 244 {
            let c = c - 180;
            (
                &NR_OF_SFB[4],
                [(c % 64) >> 4, (c % 16) >> 2, c % 4, 0],
                false,
            )
        } else {
            let c = c - 244;
            (&NR_OF_SFB[5], [c / 3, c % 3, 0, 0], false)
        }
    } else if c < 400 {
        (
            &NR_OF_SFB[0],
            [(c >> 4) / 5, (c >> 4) % 5, (c % 16) >> 2, c % 4],
            false,
        )
    } else if c < 500 {
        let c = c - 400;
        (&NR_OF_SFB[1], [(c >> 2) / 5, (c >> 2) % 5, c % 4, 0], false)
    } else {
        let c = c - 500;
        (&NR_OF_SFB[2], [c / 3, c % 3, 0, 0], true)
    };

    let short = short_blocks(gc);
    // Transmission order: long bands, then short bands with the 3 windows of each band in turn.
    let (counts, n_long, first_short) = match (short, gc.mixed_block) {
        (false, _) => (&rows[0], 21, 12),
        (true, false) => (&rows[1], 0, 0),
        (true, true) => (&rows[2], 6, 3),
    };
    let mut sf = Scalefactors {
        preflag,
        ..Default::default()
    };
    let long = sf.l.iter_mut().zip(sf.illegal_l.iter_mut()).take(n_long);
    let shorts = sf.s.iter_mut().take(12).skip(first_short).flatten();
    let illegal_shorts = sf.illegal_s.iter_mut().take(12).skip(first_short).flatten();
    let mut slots = long.chain(shorts.zip(illegal_shorts));
    for (&count, &n) in counts.iter().zip(slen.iter()) {
        let illegal = ((1u32 << n) - 1) as u8;
        for (v, ill) in slots.by_ref().take(count as usize) {
            *v = br.read(n) as u8;
            *ill = illegal;
        }
    }
    if short {
        sf.illegal_s[12] = sf.illegal_s[11];
    } else {
        sf.illegal_l[21] = sf.illegal_l[20];
    }
    sf
}
