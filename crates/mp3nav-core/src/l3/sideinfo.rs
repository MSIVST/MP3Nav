//! Layer III side information (ISO/IEC 11172-3 2.4.1.7, 2.4.2.7; 13818-3 LSF syntax).
use crate::header::Header;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct GranuleChannel {
    pub part2_3_length: u16,
    pub big_values: u16,
    pub global_gain: u8,
    pub scalefac_compress: u16,
    pub window_switching: bool,
    pub block_type: u8,
    pub mixed_block: bool,
    pub table_select: [u8; 3],
    pub subblock_gain: [u8; 3],
    pub region0_count: u8,
    pub region1_count: u8,
    pub preflag: bool,
    pub scalefac_scale: bool,
    pub count1table_select: bool,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct SideInfo {
    pub main_data_begin: u16,
    pub private_bits: u8,
    pub scfsi: [[bool; 4]; 2],
    pub gr: [[GranuleChannel; 2]; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideInfoError {
    /// Fewer bytes than the header's side-information length.
    Short,
    /// `big_values` above 288 (SPEC 7).
    BigValues,
    /// `window_switching_flag` = 1 with `block_type` 0 (SPEC 7).
    BlockType,
}

/// Compact MSB-first byte-refill bit reader for side-info fields (every read is `1 <= n <= 12`).
struct SideBits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    avail: u32,
}

impl<'a> SideBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buf: 0,
            avail: 0,
        }
    }

    #[inline(never)]
    fn read(&mut self, n: u32) -> u32 {
        while self.avail < n {
            let b = self.data.get(self.pos).copied().unwrap_or(0) as u32;
            self.pos += 1;
            self.buf |= b.wrapping_shl(24u32.wrapping_sub(self.avail));
            self.avail += 8;
        }
        let v = self.buf.wrapping_shr(32u32.wrapping_sub(n));
        self.buf = self.buf.wrapping_shl(n);
        self.avail -= n;
        v
    }
}

/// Parse the side information that follows the header (and CRC word, if any).
/// LSF has one granule, no `scfsi` and no `preflag`; `scalefac_compress` is 9 bits.
#[inline(never)]
pub fn parse(side: &[u8], h: &Header) -> Result<SideInfo, SideInfoError> {
    if side.len() < h.side_info_len() {
        return Err(SideInfoError::Short);
    }
    let lsf = h.is_lsf();
    let nch = h.channels();
    let mut r = SideBits::new(side);
    let mut si = SideInfo {
        main_data_begin: r.read(if lsf { 8 } else { 9 }) as u16,
        private_bits: r.read(match (lsf, nch) {
            (false, 1) => 5,
            (false, _) => 3,
            (true, 1) => 1,
            (true, _) => 2,
        }) as u8,
        ..SideInfo::default()
    };
    if !lsf {
        for scfsi in si.scfsi.iter_mut().take(nch) {
            for s in scfsi {
                *s = r.read(1) != 0;
            }
        }
    }
    for granule in si.gr.iter_mut().take(h.granules()) {
        for g in granule.iter_mut().take(nch) {
            g.part2_3_length = r.read(12) as u16;
            g.big_values = r.read(9) as u16;
            if g.big_values > 288 {
                return Err(SideInfoError::BigValues);
            }
            g.global_gain = r.read(8) as u8;
            g.scalefac_compress = r.read(if lsf { 9 } else { 4 }) as u16;
            g.window_switching = r.read(1) != 0;
            if g.window_switching {
                g.block_type = r.read(2) as u8;
                if g.block_type == 0 {
                    return Err(SideInfoError::BlockType);
                }
                g.mixed_block = r.read(1) != 0;
                for t in g.table_select.iter_mut().take(2) {
                    *t = r.read(5) as u8;
                }
                for s in g.subblock_gain.iter_mut() {
                    *s = r.read(3) as u8;
                }
                // Implied regions (11172-3 2.4.2.7; same for LSF in 13818-3): the first
                // region ends at long sfb 8 for pure short blocks, else 7; region1 takes
                // the remaining long bands (region0 + region1 = 20, i.e. up to line 576).
                g.region0_count = if g.block_type == 2 && !g.mixed_block {
                    8
                } else {
                    7
                };
                g.region1_count = 20 - g.region0_count;
            } else {
                for t in g.table_select.iter_mut() {
                    *t = r.read(5) as u8;
                }
                g.region0_count = r.read(4) as u8;
                g.region1_count = r.read(3) as u8;
            }
            if !lsf {
                g.preflag = r.read(1) != 0;
            }
            g.scalefac_scale = r.read(1) != 0;
            g.count1table_select = r.read(1) != 0;
        }
    }
    Ok(si)
}
