//! Frame decoder (SPEC 6, 7): one frame per call, from the bitstream to PCM.
//!
//! Layer III, per frame (ISO/IEC 11172-3 2.4.3.4): header and side information; the main data
//! appended to the bit reservoir; then per granule, for each channel scalefactors, Huffman
//! decoding and requantisation, then stereo processing of the pair, then per channel the hybrid
//! filter bank and the polyphase synthesis into interleaved PCM.
//!
//! Layers I and II (11172-3 2.4.3.2-3; SPEC 4.3): the fields before the samples are parsed and
//! checked, then each of the 12 granules goes to subband samples and, slot by slot, to the
//! polyphase synthesis (no frequency inversion).
//!
//! Damaged input (SPEC 7): every Layer III frame whose header and length are valid enters the
//! reservoir, even when it is dropped, so that the frames after it find their main data. A frame
//! is `Bad` when its side information is invalid, when it references more reservoir than is held
//! (starved), or when its `part2_3_length`s run past the main data held; filter state is then
//! untouched. The reservoir is dropped when a call skips a non-zero byte before its frame, and
//! for every Layer I or II frame, decoded or dropped, as it carries no Layer III main data, so
//! that later frames referencing the lost bytes are starved rather than misaligned (ledger R31,
//! R35); zero bytes between frames keep it. Scalefactor reads stop at `part2_3_length` (bits past
//! it read as 0), and so does Huffman decoding. A Layer I or II frame is `Bad` when its fields
//! break a SPEC 7 rule (`l12::frame::Invalid`), before any filter state changes; a decoded one
//! clears the Layer III overlap, so a Layer III frame after it starts the hybrid filter bank from
//! silence.
use crate::bits::{BitReader, WordReader, load_words};
use crate::deemphasis::{Deemph, DeemphasisMode};
use crate::header::{self, Header, Layer, Mode, Version};
use crate::l3::reservoir::Reservoir;
use crate::l3::scalefactors::{self, Scalefactors};
use crate::l3::sideinfo;
use crate::l3::{huffman, hybrid, requant, stereo};
use crate::l12::frame::{self as l12, Side};
use crate::synth::Synth;

/// Description of a decoded frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    pub channels: u8,
    /// Hz.
    pub sample_rate: u32,
    /// bit/s.
    pub bitrate: u32,
    /// 1, 2 or 3.
    pub layer: u8,
    /// 0 = MPEG-1, 1 = MPEG-2, 2 = MPEG-2.5.
    pub version: u8,
    /// `None` for an unprotected frame; `Some(false)` when the CRC fails (the frame is still
    /// decoded, ruling R26).
    pub crc_ok: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// No whole frame in the input; `used` = bytes before it.
    Truncated,
    /// Damaged, unsupported or reservoir-starved frame, dropped.
    Bad,
    /// The PCM buffer holds fewer than samples x channels values; the frame is dropped.
    SmallBuffer,
}

/// Result of one `Decoder::decode_frame` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decode {
    /// Input bytes consumed: >= 1 for every result except `Truncated`.
    pub used: usize,
    /// Samples per channel and the frame's description, or why no PCM was written.
    pub result: Result<(usize, FrameInfo), DecodeError>,
}

/// Decoder state of one stream: what persists across frames (reservoir, overlap, synthesis
/// history) and the working buffers. All zero is a valid, freshly reset decoder.
#[repr(C)]
pub struct Decoder {
    reservoir: Reservoir,
    /// Requantised lines of each channel of the current granule (Q26). Until channel 1 is
    /// requantised, `xr[1]` holds the granule's main data as words (`decode_channels`).
    xr: [[i32; 576]; 2],
    /// Hybrid filter bank overlap of each channel.
    overlap: [[[i32; 18]; 32]; 2],
    synth: [Synth; 2],
    /// Huffman values of one channel; after requantisation, the hybrid output (18 x 32 subband
    /// samples) of one channel. Layers I and II: one granule's subband samples, slot `ch * 3 + k`.
    work: [i32; 576],
    /// Scalefactors of each channel of the current granule (MPEG-1 granule 1 reuses granule 0's
    /// through scfsi; stereo takes the right channel's).
    sf: [Scalefactors; 2],
    /// Layers I and II: allocation and scalefactor indices of the current frame.
    side: Side,
    /// Layer III: side information of the current frame. Kept in the state rather than a
    /// `frame_l3` local (plan 5): ~112 B live across the whole frame otherwise.
    si: sideinfo::SideInfo,
    /// De-emphasis configuration and filter history (all-zero = Auto, cleared).
    deemph: Deemph,
    /// CRC status of the last decoded frame: 0 = none/unprotected/reset, 1 = bad, 2 = ok.
    last_crc: u8,
    /// 1 when the last `decode_frame` failed only due to Layer III bit-reservoir underflow.
    last_starved: u8,
    /// The last `decode_frame` call's work (`work` feature).
    #[cfg(feature = "work")]
    counts: crate::work::Work,
}

/// SPEC T6: decoder state of one stream.
const _: () = assert!(size_of::<Decoder>() <= 24_576);

/// Bytes copied for one scalefactor read: the longest scalefactor part is 36 values of 5 bits
/// (LSF intensity right channel), 180 bits, plus up to 7 bits of offset in the first byte.
const SF_BYTES: usize = 32;
const _: () = assert!(36 * 5 + 7 <= 8 * SF_BYTES);

impl Decoder {
    #[optimize(size)]
    pub fn new() -> Self {
        Decoder {
            reservoir: Reservoir::new(),
            xr: [[0; 576]; 2],
            overlap: [[[0; 18]; 32]; 2],
            synth: [Synth::new(), Synth::new()],
            work: [0; 576],
            sf: [Scalefactors::default(); 2],
            side: Side::default(),
            si: sideinfo::SideInfo::default(),
            deemph: Deemph::default(),
            last_crc: 0,
            last_starved: 0,
            #[cfg(feature = "work")]
            counts: crate::work::Work::default(),
        }
    }

    /// The work counts of the last `decode_frame` call (SPEC 7, Bounded work): B is the input's
    /// length, F is 1 when a frame was decoded or dropped, and the search examines the positions
    /// the sync search visits and the bytes the junk check reads.
    #[cfg(feature = "work")]
    pub fn work(&self) -> crate::work::Work {
        self.counts
    }

    /// Drop the reservoir and the filter state (seek or stream change); the next frames that
    /// reference earlier main data are `Bad`. Preserves the configured de-emphasis mode.
    #[optimize(size)]
    pub fn reset(&mut self) {
        self.reservoir.reset();
        self.overlap.as_flattened_mut().as_flattened_mut().fill(0);
        for s in &mut self.synth {
            s.reset();
        }
        self.deemph.reset_state();
        self.last_crc = 0;
        self.last_starved = 0;
    }

    /// Sets the de-emphasis filter mode (`Auto`, `Off`, `Force5015`, or `ForceJ17`).
    #[optimize(size)]
    pub fn set_deemphasis(&mut self, mode: DeemphasisMode) {
        self.deemph.set_mode(mode);
    }

    /// Current de-emphasis filter mode.
    pub fn deemphasis(&self) -> DeemphasisMode {
        self.deemph.mode()
    }

    /// CRC status of the last frame decoded by `decode_frame`:
    /// `None` if unprotected, reset, or the last call did not decode a frame;
    /// `Some(true)` if the CRC matched; `Some(false)` if the CRC failed.
    pub fn last_crc(&self) -> Option<bool> {
        match self.last_crc {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    /// True if the last `decode_frame` returned `Bad` solely because a valid Layer III frame
    /// referenced more bit-reservoir bytes than were held (mid-stream start / underflow).
    pub(crate) fn last_starved(&self) -> bool {
        self.last_starved != 0
    }

    #[inline(always)]
    fn record_crc(&mut self, crc: Option<bool>) {
        self.last_crc = match crc {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
    }

    /// Drops only the bit reservoir (the stream layer calls it when it skips non-zero junk or an
    /// incompatible frame); the filter state stays.
    #[optimize(size)]
    pub fn drop_reservoir(&mut self) {
        self.reservoir.reset();
    }

    /// Decodes the first frame at or after `input[0]`, skipping the junk before it, into
    /// interleaved `pcm` (SPEC 6).
    pub fn decode_frame(&mut self, input: &[u8], pcm: &mut [i16]) -> Decode {
        self.last_crc = 0;
        self.last_starved = 0;
        let found = header::find_frame(input);
        // Bytes skipped: those before the frame, or with no sync all but the last 3 (which may
        // start a header).
        let skipped = found.map_or(input.len().saturating_sub(3), |(at, _)| at);
        #[cfg(feature = "work")]
        {
            // The positions the sync search visited, then the bytes the junk check reads (up to
            // its first non-zero byte).
            let junk = input.get(..skipped).unwrap_or(&[]);
            let read = junk
                .iter()
                .position(|&b| b != 0)
                .map_or(junk.len(), |i| i + 1);
            let visited = found.map_or(skipped, |(at, _)| at + 1);
            let (scan, bytes) = ((visited + read) as u64, input.len() as u64);
            self.counts = crate::work::Work {
                scan,
                bytes,
                ..Default::default()
            };
        }
        // Non-zero junk (a frame with a damaged header, other data) breaks the main-data stream:
        // drop the reservoir so the frames that reference what came before it are starved, not
        // misaligned. Zero bytes keep it (SPEC 7, ledger R35).
        if input
            .get(..skipped)
            .is_some_and(|junk| junk.iter().any(|&b| b != 0))
        {
            self.reservoir.reset();
        }
        let Some((at, h)) = found else {
            return Decode {
                used: skipped,
                result: Err(DecodeError::Truncated),
            };
        };
        let Some(frame) = input.get(at..at + h.frame_len) else {
            return Decode {
                used: at,
                result: Err(DecodeError::Truncated),
            };
        };
        #[cfg(feature = "work")]
        {
            // Decoded or dropped.
            self.counts.frames = 1;
        }
        Decode {
            used: at + h.frame_len,
            result: self.frame(frame, &h, pcm),
        }
    }

    fn frame(
        &mut self,
        frame: &[u8],
        h: &Header,
        pcm: &mut [i16],
    ) -> Result<(usize, FrameInfo), DecodeError> {
        if h.layer != Layer::III {
            self.frame_l12(frame, h, pcm)
        } else {
            self.frame_l3(frame, h, pcm)
        }
    }

    /// One granule's channels: scalefactors, Huffman decode and requantization, returning
    /// each channel's Huffman end. Not inlined (plan 5): the iterator-chain locals belong
    /// here rather than in `frame_l3`'s frame, the base of every call chain (T7); the two
    /// loops' locals are disjoint, unlike the IMDCT splits that backfired.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn decode_channels(
        h: &Header,
        si: &sideinfo::SideInfo,
        gr: usize,
        gcs: &[sideinfo::GranuleChannel; 2],
        data: &[u8],
        sf: &mut [Scalefactors; 2],
        xr: &mut [[i32; 576]; 2],
        work: &mut [i32; 576],
        nch: usize,
        intensity: bool,
        start: &mut usize,
    ) -> [usize; 2] {
        let mut end = [0; 2];
        // The granule's main data as words, for the Huffman decoder. They use channel 1's line
        // buffer, which is written only after the last Huffman read: at most 2 x 4,095 bits
        // from bit offset 7, 1,025 bytes of its 2,304.
        let first = *start / 8;
        let bits = gcs.iter().take(nch).map(|gc| gc.part2_3_length as usize);
        let last = (*start + bits.sum::<usize>()).div_ceil(8);
        load_words(data.get(first..last).unwrap_or(&[]), &mut xr[1]);
        // Index-based (plan 5), not a 5-way zip chain: the nested iterator state sat in
        // this frame (392 B at O3), on the stack setter chain for scalefactors-heavy
        // files. `get` keeps it panic-free at every optimisation level.
        for ch in 0..nch {
            let (Some(gc), Some(scfsi), Some(sf_ch), Some(end_ch)) = (
                gcs.get(ch),
                si.scfsi.get(ch),
                sf.get_mut(ch),
                end.get_mut(ch),
            ) else {
                break;
            };
            let stop = *start + gc.part2_3_length as usize;
            let stop_rel = stop - 8 * first;
            let mut br = WordReader::at(&xr[1], *start - 8 * first);
            if h.is_lsf() {
                let at = read_lsf_bounded(data, *start, stop, gc, ch == 1 && intensity, sf_ch);
                br = WordReader::at(&xr[1], at - 8 * first);
            } else {
                scalefactors::read_mpeg1_into(&mut br, stop_rel, gc, scfsi, gr, sf_ch);
            }
            *end_ch = huffman::decode_no_zero(&mut br, stop_rel, gc, h, work);
            if let Some(xr_ch) = xr.get_mut(ch) {
                requant::requantize_from_huffman(work, *end_ch, gc, sf_ch, h, xr_ch);
            }
            *start = stop;
        }
        // Zero only what stereo and hybrid can read: short/mixed blocks gather up to 576, while
        // long blocks only touch lines up to the last active subband (`18 * active_long >= limit`).
        let joint = nch == 2 && h.mode == Mode::JointStereo;
        let joint_limit = end[0].max(end[1]).min(576);
        for ch in 0..nch {
            let (Some(gc), Some(xr_ch), Some(&end_ch)) =
                (gcs.get(ch), xr.get_mut(ch), end.get(ch))
            else {
                break;
            };
            let short = gc.window_switching && gc.block_type == 2;
            let limit = if joint { joint_limit } else { end_ch.min(576) };
            let zero_to = if short {
                576
            } else if limit == 0 {
                0
            } else {
                (((limit + 7) / 18 + 1) * 18).min(576)
            };
            if let Some(tail) = xr_ch.get_mut(end_ch.min(576)..zero_to) {
                tail.fill(0);
            }
        }
        end
    }

    /// A Layer III frame. Not inlined, so that its frame and the Layer I/II path's do not add up
    /// on the stack (SPEC T7).
    #[inline(never)]
    fn frame_l3(
        &mut self,
        frame: &[u8],
        h: &Header,
        pcm: &mut [i16],
    ) -> Result<(usize, FrameInfo), DecodeError> {
        let side_at = if h.protected { 6 } else { 4 };
        let main_at = side_at + h.side_info_len();
        let (Some(side), Some(main)) = (frame.get(side_at..main_at), frame.get(main_at..)) else {
            // Dropped before its main data enters the reservoir: drop the reservoir too, so the
            // frames after it are starved, not misaligned (SPEC 7, ledger R31).
            self.reservoir.reset();
            return Err(DecodeError::Bad);
        };
        let parsed = sideinfo::parse(side, h);
        // The main data enters the reservoir even when the frame is dropped (SPEC 6, 7).
        let mdb = parsed.as_ref().map_or(0, |s| s.main_data_begin as usize);
        let range = self.reservoir.push_frame(mdb, main);
        let (Ok(si), Some(range)) = (parsed, range) else {
            if parsed.is_ok() {
                self.last_starved = 1;
            }
            return Err(DecodeError::Bad);
        };
        self.si = si;
        let (nch, ngr) = (h.channels(), h.granules());
        // iter().take, not `[..n]`: the size build keeps the slice range check, a panic path.
        let bits: usize = self
            .si
            .gr
            .iter()
            .take(ngr)
            .flat_map(|g| g.iter().take(nch))
            .map(|gc| gc.part2_3_length as usize)
            .sum();
        if bits > 8 * range.len() {
            return Err(DecodeError::Bad);
        }
        let samples = 576 * ngr;
        if pcm.len() < samples * nch {
            return Err(DecodeError::SmallBuffer);
        }
        let Decoder {
            reservoir,
            xr,
            overlap,
            synth,
            work,
            sf,
            si,
            ..
        } = self;
        let Some(data) = reservoir.bytes().get(range) else {
            return Err(DecodeError::Bad);
        };
        // LSF intensity stereo reads the right channel's scalefactors differently.
        let intensity = h.mode == Mode::JointStereo && h.mode_extension & 1 != 0;
        let mut start = 0;
        // The per-granule arrays are walked with iterators (gr) and the channels with
        // checked indexes (ch, plan 5): no bounds checks that panic, so no panic path at
        // any optimisation level (SPEC 3).
        for (gr, gcs) in si.gr.iter().enumerate().take(ngr) {
            let end = Self::decode_channels(
                h, si, gr, gcs, data, sf, xr, work, nch, intensity, &mut start,
            );
            if nch == 2 {
                stereo::process(h, &gcs[1], &sf[1], xr, end);
            }
            for ch in 0..nch {
                let (Some(xr_ch), Some(gc), Some(ov), Some(syn)) = (
                    xr.get_mut(ch),
                    gcs.get(ch),
                    overlap.get_mut(ch),
                    synth.get_mut(ch),
                ) else {
                    break;
                };
                let (slots, _) = work.as_chunks_mut::<32>();
                // Never fails: `work` is an [i32; 576], always 18 chunks of 32.
                let Ok(out) = <&mut [[i32; 32]; 18]>::try_from(slots) else {
                    return Err(DecodeError::Bad);
                };
                let limit = if nch == 2 && h.mode == Mode::JointStereo {
                    end[0].max(end[1])
                } else {
                    end[ch]
                }
                .min(576);
                hybrid::hybrid_bounded(xr_ch, limit, gc, h, ov, out);
                if let Some(mut p) = pcm.get_mut(gr * 576 * nch + ch..) {
                    let step = 32 * nch;
                    for s in out.iter() {
                        syn.slot(s, p, nch);
                        p = p.get_mut(step..).unwrap_or(&mut []);
                    }
                }
            }
        }
        if nch == 1 {
            // A stereo frame after mono ones starts channel 1 from silence, not from the state
            // of the last stereo frame.
            overlap[1].as_flattened_mut().fill(0);
            synth[1].reset();
        }
        self.deemph
            .process(h.emphasis, h.sample_rate, nch, pcm, samples);
        let crc = header::crc_ok(frame, h);
        self.record_crc(crc);
        Ok((samples, frame_info(h, crc)))
    }

    /// A Layer I or II frame (SPEC 4.3, 7): 12 granules of 1 (Layer I) or 3 (Layer II) slots of
    /// subband samples each, straight into the synthesis.
    ///
    /// Not inlined, so that its frame stays out of the Layer III path's (SPEC T7; see
    /// `Synth::slot`).
    #[inline(never)]
    #[optimize(size)]
    fn frame_l12(
        &mut self,
        frame: &[u8],
        h: &Header,
        pcm: &mut [i16],
    ) -> Result<(usize, FrameInfo), DecodeError> {
        // No Layer III main data: drop the reservoir, decoded or dropped (SPEC 7, ledger R31).
        self.reservoir.reset();
        let Ok(parsed) = l12::parse(frame, h, &mut self.side) else {
            return Err(DecodeError::Bad);
        };
        let (nch, samples) = (h.channels(), h.samples_per_frame());
        if pcm.len() < samples * nch {
            return Err(DecodeError::SmallBuffer);
        }
        let Decoder {
            overlap,
            synth,
            work,
            side,
            ..
        } = self;
        let (out, _) = work.as_chunks_mut::<32>();
        // Slots decoded so far: slot t of channel ch starts at PCM sample t * 32 * nch + ch.
        let mut t = 0;
        for g in 0..12 {
            let slots = l12::granule(frame, h, side, &parsed, g, out);
            let chans = out.as_chunks::<3>().0.iter().zip(synth.iter_mut());
            for (ch, (ch_out, syn)) in chans.enumerate().take(nch) {
                for (k, s) in ch_out.iter().enumerate().take(slots) {
                    if let Some(p) = pcm.get_mut((t + k) * 32 * nch + ch..) {
                        syn.slot(s, p, nch);
                    }
                }
            }
            t += slots;
        }
        // A Layer III frame after this one starts the hybrid filter bank from silence (SPEC 7).
        overlap.as_flattened_mut().as_flattened_mut().fill(0);
        if nch == 1 {
            // A stereo frame after mono ones starts channel 1 from silence.
            synth[1].reset();
        }
        self.deemph
            .process(h.emphasis, h.sample_rate, nch, pcm, samples);
        self.record_crc(parsed.crc_ok);
        Ok((samples, frame_info(h, parsed.crc_ok)))
    }
}

/// The description of a decoded frame with header `h`.
#[optimize(size)]
fn frame_info(h: &Header, crc_ok: Option<bool>) -> FrameInfo {
    FrameInfo {
        channels: h.channels() as u8,
        sample_rate: h.sample_rate,
        bitrate: h.bitrate,
        layer: match h.layer {
            Layer::I => 1,
            Layer::II => 2,
            Layer::III => 3,
        },
        version: match h.version {
            Version::Mpeg1 => 0,
            Version::Mpeg2 => 1,
            Version::Mpeg25 => 2,
        },
        crc_ok,
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Out-of-line LSF scalefactor wrapper keeping `read_bounded`'s 32-byte buffer out of
/// `decode_channels`.
#[inline(never)]
#[optimize(size)]
fn read_lsf_bounded(
    data: &[u8],
    start: usize,
    stop: usize,
    gc: &sideinfo::GranuleChannel,
    intensity_right: bool,
    sf: &mut Scalefactors,
) -> usize {
    read_bounded(data, start, stop, |r| {
        scalefactors::read_lsf_into(r, gc, intensity_right, sf);
    })
    .1
}

/// Runs `read` (a scalefactor read) on the bits of `data` from `start`, as if every bit from
/// `stop` (where the granule's `part2_3_length` ends) on were 0, so that reads stop there
/// (SPEC 7). Returns its result and the bit position after the read, at most `stop`.
fn read_bounded<T>(
    data: &[u8],
    start: usize,
    stop: usize,
    read: impl FnOnce(&mut BitReader) -> T,
) -> (T, usize) {
    let first = start / 8;
    let mut buf = [0u8; SF_BYTES];
    let src = data.get(first..).unwrap_or(&[]);
    for (d, &s) in buf.iter_mut().zip(src) {
        *d = s;
    }
    // Clear the bits from `stop` on (MSB first): `keep` bits of byte i stay.
    let limit = stop - 8 * first;
    for (i, b) in buf.iter_mut().enumerate() {
        let keep = limit.saturating_sub(8 * i);
        if keep < 8 {
            *b &= !(0xFFu8 >> keep);
        }
    }
    let mut r = BitReader::at(&buf, start % 8);
    let v = read(&mut r);
    (v, (8 * first + r.pos()).min(stop))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scalefactor reads stop at `part2_3_length` (SPEC 7): the bits from `stop` on read as 0,
    /// and the position after the read is at most `stop`.
    #[test]
    fn scalefactor_reads_stop_at_part2_3_length() {
        let data = [0xFFu8; 40];
        // 10 bits from bit 3: 10 ones, then zeros.
        let (v, at) = read_bounded(&data, 3, 13, |r| r.read(16));
        assert_eq!((v, at), (0xFFC0, 13));
        // Within the bound, nothing changes.
        let (v, at) = read_bounded(&data, 3, 40, |r| r.read(16));
        assert_eq!((v, at), (0xFFFF, 19));
        // An empty part2_3: every read is 0.
        let (v, at) = read_bounded(&data, 300, 300, |r| r.read(32));
        assert_eq!((v, at), (0, 300));
        // A bound past the data: the bits past the end read as 0 too.
        let (v, at) = read_bounded(&data[..2], 8, 400, |r| r.read(16));
        assert_eq!((v, at), (0xFF00, 24));
        // Every bit offset and length within one 32-byte window.
        for start in 0..64 {
            for len in 0..40 {
                let (v, at) = read_bounded(&data, start, start + len, |r| r.read(32));
                let ones = len.min(32);
                assert_eq!(
                    v,
                    (!0u32).checked_shl(32 - ones as u32).unwrap_or(0),
                    "{start} {len}"
                );
                assert_eq!(at, start + ones);
            }
        }
    }
}
