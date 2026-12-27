//! Layer III scalefactors (ISO/IEC 11172-3 2.4.1.7, 2.4.2.7; 13818-3 2.4.3.2 for LSF).
use crate::bits::{BitReader, WordReader};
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

/// Reads `dst.len()` scalefactors of `slen` bits each from a single `peek32()`.
/// Precondition: `dst.len() * slen <= 32` and all bits lie before `stop`.
#[inline(never)]
fn read_sf_group(br: &mut WordReader, dst: &mut [u8], slen: u32) {
    if slen == 0 {
        dst.fill(0);
        return;
    }
    let mut w = br.peek32();
    let shift = 32 - slen;
    for v in dst.iter_mut() {
        *v = w.wrapping_shr(shift) as u8;
        w = w.wrapping_shl(slen);
    }
    br.skip(dst.len() * slen as usize);
}

/// Cold per-value bounded fallback when `part2_3_length` truncates inside the scalefactors.
#[cold]
#[inline(never)]
#[optimize(size)]
#[allow(clippy::too_many_arguments)]
fn read_mpeg1_into_bounded(
    br: &mut WordReader,
    stop: usize,
    gc: &GranuleChannel,
    scfsi: &[bool; 4],
    gr: usize,
    sf: &mut Scalefactors,
    slen1: u32,
    slen2: u32,
) {
    if short_blocks(gc) {
        let first = if gc.mixed_block {
            for v in sf.l.iter_mut().take(8) {
                *v = br.read_bounded(stop, slen1) as u8;
            }
            sf.l[8..].fill(0);
            sf.s[..3].fill([0; 3]);
            3
        } else {
            sf.l = [0; 22];
            0
        };
        for (sfb, win) in sf.s.iter_mut().enumerate().take(12).skip(first) {
            let n = if sfb < 6 { slen1 } else { slen2 };
            for v in win.iter_mut() {
                *v = br.read_bounded(stop, n) as u8;
            }
        }
        sf.s[12] = [0; 3];
    } else {
        for (g, (lo, hi, slen)) in [
            (0usize, 6usize, slen1),
            (6, 11, slen1),
            (11, 16, slen2),
            (16, 21, slen2),
        ]
        .into_iter()
        .enumerate()
        {
            if !(gr != 0 && scfsi[g])
                && let Some(dst) = sf.l.get_mut(lo..hi)
            {
                if slen == 0 {
                    dst.fill(0);
                } else {
                    for v in dst {
                        *v = br.read_bounded(stop, slen) as u8;
                    }
                }
            }
        }
        sf.l[21] = 0;
    }
}

/// Writes MPEG-1 scalefactors directly into `sf` from a `WordReader` bounded by `stop`, skipping
/// `illegal_l`/`illegal_s` (unused for MPEG-1 in `stereo::process`) and avoiding `read_bounded`'s
/// 32-byte copy/clear/mask buffer. Out of line so `read_bounded` is not duplicated in
/// `decode_channels`.
#[inline(never)]
pub(crate) fn read_mpeg1_into(
    br: &mut WordReader,
    stop: usize,
    gc: &GranuleChannel,
    scfsi: &[bool; 4],
    gr: usize,
    sf: &mut Scalefactors,
) {
    let c = (gc.scalefac_compress & 15) as usize;
    let (slen1, slen2) = (SLEN1[c] as u32, SLEN2[c] as u32);
    sf.preflag = gc.preflag;
    if short_blocks(gc) {
        let need = if gc.mixed_block {
            17 * slen1 + 18 * slen2
        } else {
            18 * slen1 + 18 * slen2
        } as usize;
        if stop.saturating_sub(br.pos()) < need {
            read_mpeg1_into_bounded(br, stop, gc, scfsi, gr, sf, slen1, slen2);
            return;
        }
        if gc.mixed_block {
            read_sf_group(br, &mut sf.l[..8], slen1);
            sf.l[8..].fill(0);
            sf.s[..3].fill([0; 3]);
            read_sf_group(br, sf.s[3..5].as_flattened_mut(), slen1);
            read_sf_group(br, sf.s[5..6].as_flattened_mut(), slen1);
        } else {
            sf.l = [0; 22];
            read_sf_group(br, sf.s[0..2].as_flattened_mut(), slen1);
            read_sf_group(br, sf.s[2..4].as_flattened_mut(), slen1);
            read_sf_group(br, sf.s[4..6].as_flattened_mut(), slen1);
        }
        read_sf_group(br, sf.s[6..9].as_flattened_mut(), slen2);
        read_sf_group(br, sf.s[9..12].as_flattened_mut(), slen2);
        sf.s[12] = [0; 3];
    } else {
        let r0 = gr == 0 || !scfsi[0];
        let r1 = gr == 0 || !scfsi[1];
        let r2 = gr == 0 || !scfsi[2];
        let r3 = gr == 0 || !scfsi[3];
        let need = (if r0 { 6 * slen1 } else { 0 }
            + if r1 { 5 * slen1 } else { 0 }
            + if r2 { 5 * slen2 } else { 0 }
            + if r3 { 5 * slen2 } else { 0 }) as usize;
        if stop.saturating_sub(br.pos()) < need {
            read_mpeg1_into_bounded(br, stop, gc, scfsi, gr, sf, slen1, slen2);
            return;
        }
        if r0 {
            read_sf_group(br, &mut sf.l[0..6], slen1);
        }
        if r1 {
            read_sf_group(br, &mut sf.l[6..11], slen1);
        }
        if r2 {
            read_sf_group(br, &mut sf.l[11..16], slen2);
        }
        if r3 {
            read_sf_group(br, &mut sf.l[16..21], slen2);
        }
        sf.l[21] = 0;
    }
}

/// MPEG-2/2.5 scalefactors (13818-3 2.4.3.2). `intensity_right`: this is the right channel of
/// an intensity-stereo frame, which selects the partition rows 3-5 from `scalefac_compress / 2`.
#[optimize(size)]
pub fn read_lsf(br: &mut BitReader, gc: &GranuleChannel, intensity_right: bool) -> Scalefactors {
    let mut sf = Scalefactors::default();
    read_lsf_into(br, gc, intensity_right, &mut sf);
    sf
}

/// Writes MPEG-2/2.5 scalefactors directly into `sf` (avoids returning `Scalefactors` by value
/// through `read_bounded` on the ARM1176 stack).
#[inline(never)]
#[optimize(size)]
pub(crate) fn read_lsf_into(
    br: &mut BitReader,
    gc: &GranuleChannel,
    intensity_right: bool,
    sf: &mut Scalefactors,
) {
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
    *sf = Scalefactors {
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
}
