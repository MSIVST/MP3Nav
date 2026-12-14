mod common;
use common::*;
use mp3nav_core::header::*;
use mp3nav_core::l3::sideinfo::*;

const M1_STEREO: [u8; 4] = [0xFF, 0xFB, 0x90, 0x64];
const M1_MONO: [u8; 4] = [0xFF, 0xFB, 0x90, 0xC4];
const LSF_STEREO: [u8; 4] = [0xFF, 0xF3, 0x48, 0x04];
const LSF_MONO: [u8; 4] = [0xFF, 0xF3, 0x48, 0xC4];

/// Distinct, in-range, non-window-switching values derived from an index.
fn gc(k: u16, lsf: bool) -> GranuleChannel {
    let b = |n: u16| (k + n) % 2 == 0;
    GranuleChannel {
        part2_3_length: 100 + 37 * k,
        big_values: 20 + 11 * k,
        global_gain: 100 + k as u8,
        scalefac_compress: if lsf { 300 + k } else { 9 + k },
        window_switching: false,
        block_type: 0,
        mixed_block: false,
        table_select: [1 + k as u8, 5 + k as u8, 9 + k as u8],
        subblock_gain: [0; 3],
        region0_count: 3 + k as u8,
        region1_count: 2 + k as u8,
        preflag: !lsf && b(1),
        scalefac_scale: b(0),
        count1table_select: b(1),
    }
}

fn put_gc(w: &mut BitWriter, g: &GranuleChannel, lsf: bool) {
    w.put(g.part2_3_length as u32, 12);
    w.put(g.big_values as u32, 9);
    w.put(g.global_gain as u32, 8);
    w.put(g.scalefac_compress as u32, if lsf { 9 } else { 4 });
    w.put(g.window_switching as u32, 1);
    if g.window_switching {
        w.put(g.block_type as u32, 2);
        w.put(g.mixed_block as u32, 1);
        for i in 0..2 {
            w.put(g.table_select[i] as u32, 5);
        }
        for i in 0..3 {
            w.put(g.subblock_gain[i] as u32, 3);
        }
    } else {
        for i in 0..3 {
            w.put(g.table_select[i] as u32, 5);
        }
        w.put(g.region0_count as u32, 4);
        w.put(g.region1_count as u32, 3);
    }
    if !lsf {
        w.put(g.preflag as u32, 1);
    }
    w.put(g.scalefac_scale as u32, 1);
    w.put(g.count1table_select as u32, 1);
}

fn build(
    h: &Header,
    mdb: u16,
    private: u8,
    scfsi: &[[bool; 4]; 2],
    gr: &[[GranuleChannel; 2]; 2],
) -> Vec<u8> {
    let lsf = h.is_lsf();
    let nch = h.channels();
    let mut w = BitWriter::new();
    w.put(mdb as u32, if lsf { 8 } else { 9 });
    let pbits = match (lsf, nch) {
        (false, 1) => 5,
        (false, _) => 3,
        (true, 1) => 1,
        (true, _) => 2,
    };
    w.put(private as u32, pbits);
    if !lsf {
        for ch in 0..nch {
            for b in 0..4 {
                w.put(scfsi[ch][b] as u32, 1);
            }
        }
    }
    for g in 0..h.granules() {
        for ch in 0..nch {
            put_gc(&mut w, &gr[g][ch], lsf);
        }
    }
    let mut v = w.bytes().to_vec();
    v.resize(h.side_info_len(), 0);
    v
}

fn roundtrip(hdr: [u8; 4], mdb: u16, private: u8) {
    let h = parse_header(hdr).unwrap();
    let lsf = h.is_lsf();
    let (nch, ngr) = (h.channels(), h.granules());
    let mut scfsi = [[false; 4]; 2];
    let mut gr = [[GranuleChannel::default(); 2]; 2];
    if !lsf {
        scfsi[0] = [true, false, true, false];
        if nch == 2 {
            scfsi[1] = [false, true, true, false];
        }
    }
    for g in 0..ngr {
        for ch in 0..nch {
            gr[g][ch] = gc((g * 2 + ch) as u16 + 1, lsf);
        }
    }
    let side = build(&h, mdb, private, &scfsi, &gr);
    assert_eq!(side.len(), h.side_info_len());
    let si = parse(&side, &h).unwrap();
    assert_eq!(si.main_data_begin, mdb);
    assert_eq!(si.private_bits, private);
    assert_eq!(si.scfsi, scfsi);
    assert_eq!(si.gr, gr);
}

#[test]
fn mpeg1_stereo_roundtrip() {
    roundtrip(M1_STEREO, 300, 5);
}
#[test]
fn mpeg1_mono_roundtrip() {
    roundtrip(M1_MONO, 300, 21);
}
#[test]
fn lsf_stereo_roundtrip() {
    roundtrip(LSF_STEREO, 200, 2);
}
#[test]
fn lsf_mono_roundtrip() {
    roundtrip(LSF_MONO, 200, 1);
}

fn ws_gc(block_type: u8, mixed: bool) -> GranuleChannel {
    GranuleChannel {
        part2_3_length: 500,
        big_values: 100,
        global_gain: 150,
        scalefac_compress: 7,
        window_switching: true,
        block_type,
        mixed_block: mixed,
        table_select: [13, 27, 0],
        subblock_gain: [1, 5, 7],
        ..Default::default()
    }
}

fn parse_one(g: GranuleChannel) -> Result<SideInfo, SideInfoError> {
    let h = parse_header(M1_MONO).unwrap();
    let mut gr = [[GranuleChannel::default(); 2]; 2];
    gr[0][0] = g;
    parse(&build(&h, 0, 0, &[[false; 4]; 2], &gr), &h)
}

#[test]
fn window_switching_fields() {
    let g = parse_one(ws_gc(2, true)).unwrap().gr[0][0];
    assert!(g.window_switching && g.mixed_block);
    assert_eq!(g.block_type, 2);
    assert_eq!(g.table_select, [13, 27, 0]);
    assert_eq!(g.subblock_gain, [1, 5, 7]);
}

#[test]
fn window_switching_implied_regions() {
    // 11172-3 2.4.2.7: short, not mixed -> region0 8; otherwise 7; region0+region1 = 20.
    for (bt, mixed, r0) in [(2, false, 8), (2, true, 7), (1, false, 7), (3, false, 7)] {
        let g = parse_one(ws_gc(bt, mixed)).unwrap().gr[0][0];
        assert_eq!(
            (g.region0_count, g.region1_count),
            (r0, 20 - r0),
            "bt {bt} mixed {mixed}"
        );
    }
}

#[test]
fn big_values_289_is_error() {
    let mut g = gc(1, false);
    g.big_values = 289;
    assert_eq!(parse_one(g).unwrap_err(), SideInfoError::BigValues);
    g.big_values = 288;
    assert!(parse_one(g).is_ok());
}

#[test]
fn ws_with_block_type_0_is_error() {
    assert_eq!(
        parse_one(ws_gc(0, false)).unwrap_err(),
        SideInfoError::BlockType
    );
}

#[test]
fn short_slice_is_error() {
    let h = parse_header(M1_STEREO).unwrap();
    let side = vec![0u8; h.side_info_len() - 1];
    assert_eq!(parse(&side, &h).unwrap_err(), SideInfoError::Short);
}

#[test]
fn fixtures_parse() {
    let files = layer3_valid();
    assert!(!files.is_empty());
    let mut frames = 0;
    for f in files {
        let data = read(&f);
        let mut pos = 0;
        while let Some((off, h)) = find_frame(&data[pos..]) {
            let start = pos + off;
            let sstart = start + 4 + if h.protected { 2 } else { 0 };
            let end = start + h.frame_len;
            if end > data.len() {
                break;
            }
            let si = parse(&data[sstart..end], &h)
                .unwrap_or_else(|e| panic!("{}: frame at {start}: {e:?}", f.display()));
            assert!(si.main_data_begin <= if h.is_lsf() { 255 } else { 511 });
            for g in 0..h.granules() {
                for ch in 0..h.channels() {
                    assert!(si.gr[g][ch].part2_3_length <= 4095);
                }
            }
            frames += 1;
            pos = end;
        }
    }
    assert!(frames > 0);
}
