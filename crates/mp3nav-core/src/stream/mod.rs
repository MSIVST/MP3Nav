//! The stream API (SPEC 6.1): open and read over a byte source, with tags, gapless trim and
//! duration. The caller passes the same window bytes and source to every call.

pub mod source;
pub mod tags;
pub mod window;
pub mod xing;

use crate::decoder::Decoder;
pub use crate::deemphasis::DeemphasisMode;
use crate::header::{Header, Layer, compatible, find_frame, parse_header};
use source::Source;
use window::Window;
use xing::Xing;

/// One checkpoint in a caller-allocated VBR frame index (`Stream::build_index` /
/// `Stream::seek_indexed`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeekEntry {
    /// Byte offset of the audio frame header in the source.
    pub offset: u64,
    /// Zero-based audio frame index (`decoded_sample = frame * spf`).
    pub frame: u64,
}

/// Why a stream call failed (C values: -1, -2, -3, -4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamError {
    Format,
    Unsupported,
    Decode,
    Arg,
}

/// Samples per channel of one frame, at most (Layer II and MPEG-1 Layer III).
const PCM_SAMPLES: usize = 1152;
/// Bytes the window should hold when a frame is searched for. The longest frame `parse_header`
/// accepts is 2,881 bytes (MPEG-2.5 Layer II, 160 kbit/s, 8 kHz), so a long frame and the header
/// after it can exceed this; the window then fills again (`locate`, `confirm`) and nothing sizes
/// a buffer by it.
const LOOKAHEAD: usize = 2048;
/// How far into the input the first frame may start, counted from the end of the ID3v2 tags.
const FIRST_FRAME_SCAN: u64 = 131_072;
/// Frames the bitrate scan walks.
const SCAN_FRAMES: u32 = 64;
/// Decoder delay of the filter bank, added to the encoder delay (SPEC 6.1, gapless trim).
const DECODER_DELAY: u64 = 529;

const CLOSED: u8 = 0;
const OPEN: u8 = 1;
/// A source failure was seen; every later call returns `Decode`.
const FAILED: u8 = 2;

const DURATION_NONE: u8 = 0;
const DURATION_ESTIMATED: u8 = 1;
const DURATION_EXACT: u8 = 2;

/// An open stream. All zero is a closed stream. Fixed-width integers only, so the host and ARM
/// layouts agree.
#[repr(C)]
pub struct Stream {
    dec: Decoder,
    /// The frame being returned: `pcm_at..pcm_n` samples per channel are still to come.
    pcm: [i16; 2 * PCM_SAMPLES],
    window: Window,
    xing: Xing,
    /// Offset of the tag frame (when `has_tag`).
    tag_off: u64,
    /// The zero runs confirming has scanned (SPEC 6.1 Limits, zero-run scan).
    runs: Runs,
    /// Offset of the first audio frame, as far as it is known before reading.
    audio_start: u64,
    /// End of the audio range; 0 when the source is forward-only.
    audio_end: u64,
    /// Decoded samples before `lo` are not output; from `hi` on neither (`u64::MAX` = no bound).
    lo: u64,
    hi: u64,
    /// The decoded index output starts at: `lo`, or the target of the last seek.
    start: u64,
    /// Decoded samples so far, and the decoded index of the next sample `read` returns.
    decoded: u64,
    next: u64,
    duration: u64,
    rate: u32,
    spf: u32,
    mean_bitrate: u32,
    skipped: u32,
    pcm_at: u32,
    pcm_n: u32,
    /// The first frame's header bytes: what later frames must be compatible with.
    first: [u8; 4],
    /// Last output sample per channel before packet-loss concealment (`plc_enabled != 0`).
    plc_last: [i16; 2],
    state: u8,
    channels: u8,
    has_tag: u8,
    cbr: u8,
    joined: u8,
    duration_kind: u8,
    done: u8,
    /// 1 from a seek's decoder reset until the first frame decodes: frames dropped meanwhile are
    /// starved by the reset, not damaged, and are not counted (SPEC 6.1, R25).
    reset: u8,
    /// 1 once at least one frame has decoded (or after a non-zero seek); while 0, initial
    /// reservoir-starved Layer III frames emit silence instead of dropping the timeline slot.
    seen_good: u8,
    /// 1 when optional packet-loss concealment (PLC) is enabled on dropped/cut frames.
    plc_enabled: u8,
    /// Consecutive dropped/concealed frames while PLC is active (saturates at 255).
    plc_dropped: u8,
    /// 1 when the next valid decoded frame should ramp in smoothly after PLC concealment.
    plc_fade_in: u8,
    /// 1 when the previous step skipped an incompatible frame and the next frame must confirm.
    need_confirm: u8,
    /// The current call's work, apart from what the window and the zero-run scan count
    /// (`work` feature; `Stream::work`).
    #[cfg(feature = "work")]
    work: crate::work::Work,
}

impl Default for Stream {
    fn default() -> Self {
        Stream {
            dec: Decoder::new(),
            pcm: [0; 2 * PCM_SAMPLES],
            window: Window::default(),
            xing: Xing::default(),
            tag_off: 0,
            runs: Runs::new(),
            audio_start: 0,
            audio_end: 0,
            lo: 0,
            hi: 0,
            start: 0,
            decoded: 0,
            next: 0,
            duration: 0,
            rate: 0,
            spf: 0,
            mean_bitrate: 0,
            skipped: 0,
            pcm_at: 0,
            pcm_n: 0,
            first: [0; 4],
            plc_last: [0; 2],
            state: CLOSED,
            channels: 0,
            has_tag: 0,
            cbr: 0,
            joined: 0,
            duration_kind: DURATION_NONE,
            done: 0,
            reset: 0,
            seen_good: 0,
            plc_enabled: 0,
            plc_dropped: 0,
            plc_fade_in: 0,
            need_confirm: 0,
            #[cfg(feature = "work")]
            work: crate::work::Work::default(),
        }
    }
}

/// What `locate` found.
enum Located {
    /// A frame of this length starts the window and fits in it.
    Frame(usize),
    /// An incompatible frame was skipped and should be concealed (only when PLC is enabled).
    Incompatible,
    /// A frame starts the window but the input or the audio range ends inside it.
    Cut,
    /// No more frames.
    End,
}

/// How much of the input after a candidate frame can still be seen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    /// More input may follow what is held.
    More,
    /// The window is full.
    Full,
    /// The input or the audio range ends.
    End,
}

/// Most zero runs `Runs` holds: at most 47 are live (`docs/bounded-work.md`), and one spare.
const RUNS: usize = 48;
/// The shortest zero run `Runs` remembers. A shorter one may be scanned again, by each candidate
/// whose look-ahead lands in it.
const RUN_MIN: u64 = 64;

/// A zero run, as source offsets `[start, end)`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Run {
    start: u64,
    end: u64,
}

/// `1 << i`, for a run index `i` (< `RUNS` < 64).
fn bit(i: usize) -> u64 {
    1u64.wrapping_shl(i as u32)
}

/// The zero runs of 64 bytes or more that confirming has scanned (SPEC 6.1 Limits, zero-run
/// scan), sorted and disjoint, as source offsets. A run is forgotten when the search passes it, and
/// all are on `open`, a seek and every other window reset. An open run ends where what was held
/// ended when it was scanned: the bytes after it were not seen yet. All zero is an empty table.
#[repr(C)]
struct Runs {
    runs: [Run; RUNS],
    /// Bit i set: run i is open.
    open: u64,
    n: u32,
    /// Zero bytes compared since the call began (`work` feature).
    #[cfg(feature = "work")]
    compared: u64,
}

impl Runs {
    const fn new() -> Self {
        Runs {
            runs: [Run { start: 0, end: 0 }; RUNS],
            open: 0,
            n: 0,
            #[cfg(feature = "work")]
            compared: 0,
        }
    }

    fn clear(&mut self) {
        (self.n, self.open) = (0, 0);
    }

    fn live(&self) -> &[Run] {
        self.runs.get(..self.n as usize).unwrap_or(&[])
    }

    fn get(&self, i: usize) -> Option<Run> {
        self.live().get(i).copied()
    }

    fn is_open(&self, i: usize) -> bool {
        self.open & bit(i) != 0
    }

    fn set(&mut self, i: usize, r: Run, open: bool) {
        if let Some(d) = self.runs.get_mut(i) {
            *d = r;
        }
        self.open = if open {
            self.open | bit(i)
        } else {
            self.open & !bit(i)
        };
    }

    /// Forgets the runs that end at or before `pos`: the search has passed them.
    fn drop_before(&mut self, pos: u64) {
        let (k, n) = (
            self.live().partition_point(|r| r.end <= pos),
            self.n as usize,
        );
        if k == 0 {
            return;
        }
        for j in k..n {
            if let Some(&r) = self.runs.get(j) {
                self.set(j - k, r, self.is_open(j));
            }
        }
        self.open &= bit(n - k) - 1;
        self.n = (n - k) as u32;
    }

    /// Removes run `i`; the runs after it move down one.
    fn remove(&mut self, i: usize) {
        let n = self.n as usize;
        if i >= n {
            return;
        }
        for j in i + 1..n {
            if let Some(&r) = self.runs.get(j) {
                self.set(j - 1, r, self.is_open(j));
            }
        }
        self.open &= bit(n - 1) - 1;
        self.n = (n - 1) as u32;
    }

    /// Inserts `r` as run `i`; the runs from `i` on move up one. When the table is full, the run
    /// farthest ahead is forgotten (`docs/bounded-work.md` shows it never is).
    fn insert(&mut self, i: usize, r: Run, open: bool) {
        let mut n = self.n as usize;
        if i > n || i >= RUNS {
            return;
        }
        if n >= RUNS {
            n = RUNS - 1;
        }
        for j in (i..n).rev() {
            if let Some(&m) = self.runs.get(j) {
                self.set(j + 1, m, self.is_open(j));
            }
        }
        self.set(i, r, open);
        self.n = (n + 1) as u32;
    }

    /// The offset of the first non-zero byte at or after source offset `at`, or the end of
    /// `rest` when zero bytes run to it. `rest` holds the bytes from `at` to the end of what is
    /// held. `seen` is where this candidate's last answer ended (bytes `[at, seen)` are zero; at
    /// most `at` for none), and is set to this answer.
    ///
    /// Inside a remembered run the answer is its end, with no scan, unless it is open and more is
    /// held now: the scan then goes on from its end. Otherwise the scan starts at `at` (or `seen`)
    /// and stops at a non-zero byte, at the start of a remembered run (which then starts at `at`),
    /// or at the end of what is held (an open run). A result of 64 bytes or more is remembered.
    fn zero_end(&mut self, rest: &[u8], at: u64, seen: &mut u64) -> u64 {
        let held = at.saturating_add(rest.len() as u64);
        let i = self.live().partition_point(|r| r.end <= at);
        // The remembered run that holds [at, known), if any.
        let mut cur = None;
        let mut known = (*seen).max(at).min(held);
        if let Some(r) = self.get(i).filter(|r| r.start <= at) {
            known = known.max(r.end.min(held));
            cur = Some(i);
        }
        loop {
            if cur.is_some_and(|k| !self.is_open(k) || known >= held) {
                break;
            }
            let j = cur.map_or(i, |k| k + 1);
            let next = self.get(j).map_or(u64::MAX, |r| r.start);
            let limit = next.min(held);
            known = known.min(limit);
            let from = known.saturating_sub(at) as usize;
            let to = limit.saturating_sub(at) as usize;
            let zeros = rest
                .get(from..to)
                .map_or(0, |z| z.iter().take_while(|&&b| b == 0).count());
            #[cfg(feature = "work")]
            {
                self.compared += zeros as u64;
            }
            known = known.saturating_add(zeros as u64);
            if known == next {
                // Run j starts here: one run from `at` to its end.
                let Some(rj) = self.get(j) else { break };
                match cur {
                    Some(k) => {
                        let open = self.is_open(j);
                        self.remove(j);
                        if let Some(rk) = self.get(k) {
                            self.set(
                                k,
                                Run {
                                    start: rk.start,
                                    end: rj.end,
                                },
                                open,
                            );
                        }
                    }
                    None => {
                        self.set(
                            j,
                            Run {
                                start: at,
                                end: rj.end,
                            },
                            self.is_open(j),
                        );
                        cur = Some(j);
                    }
                }
                known = rj.end.min(held);
                continue;
            }
            // A non-zero byte, or the end of what is held (an open run).
            let open = known >= held;
            match cur {
                Some(k) => {
                    if let Some(rk) = self.get(k) {
                        self.set(
                            k,
                            Run {
                                start: rk.start,
                                end: known,
                            },
                            open,
                        );
                    }
                }
                None if known.saturating_sub(at) >= RUN_MIN => self.insert(
                    i,
                    Run {
                        start: at,
                        end: known,
                    },
                    open,
                ),
                None => {}
            }
            break;
        }
        *seen = known;
        known
    }
}

/// SPEC 6.1 (Open step 3): the frame at `data[0]` is confirmed when the next non-zero byte after
/// it starts a compatible header, or when only zero bytes follow it up to the end of what can be
/// seen. `None` = undecided, more input is needed.
///
/// `pos` is the source offset of `data[0]`. The zero run after the frame comes from `runs`
/// (`Runs::zero_end`), which scans each byte once, plus fewer than 64 bytes per candidate; `seen`
/// is the candidate's last answer, so that no byte is compared twice for it (SPEC 6.1 Limits).
fn confirmed(
    data: &[u8],
    h: &Header,
    last: Last,
    pos: u64,
    runs: &mut Runs,
    seen: &mut u64,
) -> Option<bool> {
    let Some(rest) = data.get(h.frame_len..) else {
        return if last == Last::More {
            None
        } else {
            Some(false)
        };
    };
    let at = pos.saturating_add(h.frame_len as u64);
    let zeros = (runs.zero_end(rest, at, seen).saturating_sub(at) as usize).min(rest.len());
    let next = rest.get(zeros..).unwrap_or(&[]);
    if next.is_empty() {
        return if last == Last::More { None } else { Some(true) };
    }
    match next.get(..4).and_then(|w| <[u8; 4]>::try_from(w).ok()) {
        Some(w) => Some(parse_header(w).is_ok_and(|n| compatible(h, &n))),
        None => match last {
            Last::More => None,
            // A header cut by the end of a full window cannot be looked at.
            Last::Full => Some(true),
            Last::End => Some(false),
        },
    }
}

/// Reads until `buf` is full or the source ends; returns the bytes delivered. A source that
/// reports more than it was asked for is clamped.
#[optimize(size)]
fn read_full(buf: &mut [u8], src: &mut dyn Source) -> usize {
    let mut got = 0;
    while got < buf.len() {
        let m = match buf.get_mut(got..) {
            Some(rest) => src.read(rest).min(rest.len()),
            None => 0,
        };
        if m == 0 {
            break;
        }
        got += m;
    }
    got
}

impl Stream {
    /// Smallest window `open` and `read` accept, in bytes.
    pub const MIN_WINDOW: usize = 4096;

    /// The work counts of the last `open`, `read` or `seek` call (SPEC 7, Bounded work;
    /// `docs/bounded-work.md`).
    #[cfg(feature = "work")]
    pub fn work(&self) -> crate::work::Work {
        let (moved, read) = self.window.work();
        let mut w = self.work;
        w.scan += self.runs.compared;
        w.moved += moved;
        w.bytes += read;
        w
    }

    /// Starts counting a call's work: B starts at the bytes held.
    #[cfg(feature = "work")]
    fn begin_work(&mut self) {
        self.work = crate::work::Work {
            bytes: self.window.held(),
            ..Default::default()
        };
        self.runs.compared = 0;
        self.window.begin_work();
    }

    /// Opens the stream: tags, first frame, Xing/Info tag, joined-file check, bitrate scan and
    /// duration (SPEC 6.1, Open). `win` is the input window, which every later call gets again.
    #[optimize(size)]
    pub fn open(&mut self, win: &mut [u8], src: &mut dyn Source) -> Result<(), StreamError> {
        #[cfg(feature = "work")]
        self.begin_work();
        if win.len() < Self::MIN_WINDOW {
            return Err(StreamError::Arg);
        }
        self.clear();
        // The bytes held before are dropped unexamined: B counts what open reads.
        #[cfg(feature = "work")]
        self.begin_work();
        let r = self.open_stream(win, src);
        self.state = if r.is_ok() { OPEN } else { CLOSED };
        r
    }

    #[optimize(size)]
    fn clear(&mut self) {
        self.dec.reset();
        self.dec.set_deemphasis(DeemphasisMode::Auto);
        self.window = Window::default();
        self.xing = Xing::default();
        (self.tag_off, self.audio_start, self.audio_end) = (0, 0, 0);
        (self.lo, self.hi, self.start, self.decoded, self.next) = (0, 0, 0, 0, 0);
        self.duration = 0;
        (self.rate, self.spf, self.mean_bitrate, self.skipped) = (0, 0, 0, 0);
        (self.pcm_at, self.pcm_n, self.first, self.plc_last) = (0, 0, [0; 4], [0; 2]);
        (self.state, self.channels, self.has_tag, self.cbr) = (CLOSED, 0, 0, 0);
        (self.joined, self.duration_kind, self.done, self.reset) = (0, DURATION_NONE, 0, 0);
        (
            self.seen_good,
            self.plc_enabled,
            self.plc_dropped,
            self.plc_fade_in,
            self.need_confirm,
        ) = (0, 0, 0, 0, 0);
        self.runs.clear();
    }

    /// Enables or disables optional packet-loss concealment (PLC) for damaged, incompatible or
    /// truncated frames. Default is `false` (off). Persists across `seek`; reset by `open`.
    #[optimize(size)]
    pub fn set_plc(&mut self, enable: bool) {
        self.plc_enabled = u8::from(enable);
        if !enable {
            self.plc_dropped = 0;
            self.plc_fade_in = 0;
            self.plc_last = [0; 2];
        }
    }

    /// Whether optional packet-loss concealment (PLC) is enabled.
    pub fn plc(&self) -> bool {
        self.plc_enabled != 0
    }

    /// Sets the de-emphasis filter mode (`Auto`, `Off`, `Force5015`, or `ForceJ17`).
    /// Default is `Auto`. Persists across `seek`; reset by `open`.
    #[optimize(size)]
    pub fn set_deemphasis(&mut self, mode: DeemphasisMode) {
        self.dec.set_deemphasis(mode);
    }

    /// Current de-emphasis filter mode.
    pub fn deemphasis(&self) -> DeemphasisMode {
        self.dec.deemphasis()
    }

    /// Moves the source and the window to `pos`, forgetting the zero runs.
    #[optimize(size)]
    fn goto(&mut self, pos: u64, src: &mut dyn Source) -> bool {
        let ok = src.seek(pos);
        if ok {
            self.window.reset_at(pos);
            self.runs.clear();
        }
        ok
    }

    /// Reads the last `min(len, 160)` bytes of the source into the front of `win` and returns
    /// the length of the ID3v1 and APEv2 tags there; the source is then back at 0.
    #[optimize(size)]
    fn trailing_tags(&mut self, win: &mut [u8], src: &mut dyn Source, len: u64) -> Option<u64> {
        let n = len.min(160);
        if !src.seek(len - n) {
            return None;
        }
        let got = read_full(win.get_mut(..n as usize)?, src);
        #[cfg(feature = "work")]
        {
            self.work.bytes += got as u64;
        }
        let total = tags::trailing_tags_len(win.get(..got)?, len);
        self.goto(0, src).then_some(total)
    }

    /// Walks frames inside an unsync-free ID3v2 tag starting at the window's front, returning
    /// the first valid `iTunSMPB` `COMM`/`COM` frame (if any) and consuming the entire tag.
    /// Non-`COMM` frames and frames larger than 512 bytes are skipped via `Window::skip`, keeping
    /// compaction bounded (`h < 512 << W`, so `moved <= B / 7`, within `Work::check`).
    #[inline(never)]
    #[optimize(size)]
    fn scan_id3v2_itunsmpb(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        hdr: tags::Id3v2Header,
    ) -> Result<Option<tags::ItunSmpb>, StreamError> {
        // Tag-level unsynchronisation: skip whole tag without decoding frame bodies.
        if hdr.flags & 0x80 != 0 {
            return if self.window.skip(hdr.total_len(), win, src) {
                Ok(None)
            } else {
                Err(StreamError::Format)
            };
        }
        self.window.consume(10);
        let mut rem = hdr.body_len;
        let mut found = None;

        // Optional extended header (ID3v2.3 / ID3v2.4, flag 0x40).
        if hdr.flags & 0x40 != 0 && hdr.version >= 3 {
            if rem < 4 {
                return if self
                    .window
                    .skip(rem.saturating_add(hdr.footer_len), win, src)
                {
                    Ok(None)
                } else {
                    Err(StreamError::Format)
                };
            }
            if self.window.data(win).len() < 4 {
                self.window.fill(win, src);
            }
            let Some(eb) = self
                .window
                .data(win)
                .get(..4)
                .and_then(|w| <[u8; 4]>::try_from(w).ok())
            else {
                return Err(StreamError::Format);
            };
            let ext = if hdr.version == 3 {
                Some(u64::from(u32::from_be_bytes(eb)).saturating_add(4))
            } else if eb.iter().all(|&b| b < 0x80) {
                let sz = (u64::from(eb[0]) << 21)
                    | (u64::from(eb[1]) << 14)
                    | (u64::from(eb[2]) << 7)
                    | u64::from(eb[3]);
                (sz >= 6).then_some(sz)
            } else {
                None
            };
            match ext {
                Some(e) if e <= rem => {
                    if !self.window.skip(e, win, src) {
                        return Err(StreamError::Format);
                    }
                    rem -= e;
                }
                _ => {
                    return if self
                        .window
                        .skip(rem.saturating_add(hdr.footer_len), win, src)
                    {
                        Ok(None)
                    } else {
                        Err(StreamError::Format)
                    };
                }
            }
        }

        let (fhdr_len, id_len) = if hdr.version == 2 { (6usize, 3usize) } else { (10, 4) };
        while rem >= fhdr_len as u64 {
            if self.window.data(win).len() < fhdr_len {
                self.window.fill(win, src);
            }
            let data = self.window.data(win);
            if data.len() < fhdr_len {
                return Err(StreamError::Format);
            }
            let mut fhdr = [0u8; 10];
            for (d, &s) in fhdr.iter_mut().zip(data.iter()).take(fhdr_len) {
                *d = s;
            }
            let valid_id = fhdr
                .get(..id_len)
                .is_some_and(|id| id.iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit()));
            if !valid_id {
                break;
            }
            let fsize = match hdr.version {
                2 => Some(
                    (u64::from(fhdr[3]) << 16) | (u64::from(fhdr[4]) << 8) | u64::from(fhdr[5]),
                ),
                3 => Some(u64::from(u32::from_be_bytes([
                    fhdr[4], fhdr[5], fhdr[6], fhdr[7],
                ]))),
                _ => {
                    let sb = [fhdr[4], fhdr[5], fhdr[6], fhdr[7]];
                    if sb.iter().all(|&b| b < 0x80) {
                        Some(
                            (u64::from(sb[0]) << 21)
                                | (u64::from(sb[1]) << 14)
                                | (u64::from(sb[2]) << 7)
                                | u64::from(sb[3]),
                        )
                    } else {
                        None
                    }
                }
            };
            let Some(fsize) = fsize.filter(|&s| s > 0 && s <= rem - fhdr_len as u64) else {
                break;
            };
            self.window.consume(fhdr_len);
            rem -= fhdr_len as u64;

            let is_comm = if hdr.version == 2 {
                fhdr.get(..3) == Some(b"COM".as_slice())
            } else {
                fhdr.get(..4) == Some(b"COMM".as_slice())
            };
            let (skip_frame, dli) = match hdr.version {
                3 => (fhdr[9] & 0xC0 != 0, 0usize),
                4 => (fhdr[9] & 0x0E != 0, if fhdr[9] & 0x01 != 0 { 4 } else { 0 }),
                _ => (false, 0),
            };
            if is_comm && !skip_frame && fsize <= 512 && fsize > dli as u64 {
                let n = fsize as usize;
                if self.window.data(win).len() < n {
                    self.window.fill(win, src);
                }
                let data = self.window.data(win);
                if data.len() < n {
                    return Err(StreamError::Format);
                }
                if let Some(body) = data.get(dli..n) {
                    found = tags::parse_itunsmpb_comm(body);
                }
                self.window.consume(n);
                rem -= fsize;
                if found.is_some() {
                    break;
                }
            } else {
                if !self.window.skip(fsize, win, src) {
                    return Err(StreamError::Format);
                }
                rem -= fsize;
            }
        }
        let left = rem.saturating_add(hdr.footer_len);
        if left > 0 && !self.window.skip(left, win, src) {
            return Err(StreamError::Format);
        }
        Ok(found)
    }

    #[optimize(size)]
    fn open_stream(&mut self, win: &mut [u8], src: &mut dyn Source) -> Result<(), StreamError> {
        let file_len = src.len().filter(|_| src.seek(0));
        self.window.reset_at(0);
        let mut audio_end = None;
        if let Some(len) = file_len {
            if len == 0 {
                return Err(StreamError::Format);
            }
            let tags = self
                .trailing_tags(win, src, len)
                .ok_or(StreamError::Decode)?;
            audio_end = Some(len - tags).filter(|&e| e != len);
        }

        // 1. ID3v2 tags, any number in a row; also scan for Apple iTunSMPB gapless comment.
        let mut itunsmpb = None;
        loop {
            if self.window.data(win).len() < 10 {
                self.window.fill(win, src);
            }
            let Some(hdr) = tags::id3v2_header(self.window.data(win)) else {
                break;
            };
            if itunsmpb.is_none() {
                itunsmpb = self.scan_id3v2_itunsmpb(win, src, hdr)?;
            } else if !self.window.skip(hdr.total_len(), win, src) {
                return Err(StreamError::Format);
            }
        }
        let start = self.window.pos();

        // 2, 3. The audio range, and the first frame in it. A trailing tag counts only when it
        // lies after the first frame, so a frame found nowhere before it means the range runs
        // to the end of the file.
        let mut found = None;
        if let Some(e) = audio_end.filter(|&e| e > start) {
            self.window.set_limit(Some(e));
            match self.locate(win, src, true, false) {
                Located::Frame(len) => found = Some((len, Some(e))),
                _ if !self.goto(start, src) => return Err(StreamError::Decode),
                _ => {}
            }
        }
        if found.is_none() {
            self.window.set_limit(None);
            if let Located::Frame(len) = self.locate(win, src, true, false) {
                found = Some((len, None));
            }
        }
        let Some((flen, end)) = found else {
            return Err(StreamError::Format);
        };
        self.audio_end = file_len.map_or(0, |len| end.unwrap_or(len));
        self.open_first_frame(win, src, flen, file_len.is_some(), itunsmpb)
    }

    /// Open steps 3-6 once the first frame, `flen` bytes at the window's start, is found.
    #[optimize(size)]
    fn open_first_frame(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        flen: usize,
        seekable: bool,
        itunsmpb: Option<tags::ItunSmpb>,
    ) -> Result<(), StreamError> {
        let data = self.window.data(win);
        let (Some(first), Some(frame)) = (
            data.get(..4).and_then(|w| <[u8; 4]>::try_from(w).ok()),
            data.get(..flen),
        ) else {
            return Err(StreamError::Format);
        };
        let h = parse_header(first).map_err(|_| StreamError::Format)?;
        self.first = first;
        self.channels = h.channels() as u8;
        self.rate = h.sample_rate;
        self.spf = h.samples_per_frame() as u32;
        let off = self.window.pos();
        self.audio_start = off;
        // The first frame is scanned: its header parsed, its Xing tag looked for.
        #[cfg(feature = "work")]
        {
            self.work.frames += 1;
        }
        // 4. The Xing/Info tag frame is not played.
        if let Some(x) = xing::parse(frame, &h) {
            self.xing = x;
            self.has_tag = 1;
            self.tag_off = off;
            self.audio_start = off.saturating_add(flen as u64);
            self.window.consume(flen);
        }
        let x = &self.xing;
        let spf = u64::from(self.spf);
        let lame = x.lame;
        let skip = if lame {
            u64::from(x.delay) + DECODER_DELAY
        } else {
            0
        };
        let frames = if self.has_tag != 0 {
            u64::from(x.frames)
        } else {
            0
        };

        // 5. Joined files: a header where the tag's byte count ends, inside the audio range.
        if seekable && frames > 0 && x.bytes > 0 {
            let at = self.tag_off.saturating_add(u64::from(x.bytes));
            if at < self.audio_end {
                if !self.goto(at, src) {
                    return Err(StreamError::Decode);
                }
                let got = win.get_mut(..4).map_or(0, |b| read_full(b, src));
                #[cfg(feature = "work")]
                {
                    self.work.bytes += got as u64;
                }
                let head = win.get(..4).and_then(|w| <[u8; 4]>::try_from(w).ok());
                self.joined = (got == 4 && head.is_some_and(|w| parse_header(w).is_ok())) as u8;
            }
        }

        // 6. Bitrate scan: up to 64 frames from the first audio frame.
        self.mean_bitrate = h.bitrate;
        if seekable {
            if !self.goto(self.audio_start, src) {
                return Err(StreamError::Decode);
            }
            let (mut sum, mut n, mut same) = (0u64, 0u32, true);
            let mut first_rate = 0;
            while n < SCAN_FRAMES {
                if self.window.data(win).len() < 4 {
                    self.window.fill(win, src);
                }
                let head = self
                    .window
                    .data(win)
                    .get(..4)
                    .and_then(|w| <[u8; 4]>::try_from(w).ok());
                let Some(g) = head
                    .and_then(|w| parse_header(w).ok())
                    .filter(|g| compatible(&h, g))
                else {
                    break;
                };
                if n == 0 {
                    first_rate = g.bitrate;
                }
                same &= g.bitrate == first_rate;
                sum += u64::from(g.bitrate);
                n += 1;
                #[cfg(feature = "work")]
                {
                    self.work.frames += 1;
                }
                if !self.window.skip(g.frame_len as u64, win, src) {
                    break;
                }
            }
            if n > 0 {
                self.mean_bitrate = (sum / u64::from(n).max(1)) as u32;
            }
            self.cbr = (n > 0 && same && !(self.has_tag != 0 && self.xing.vbr)) as u8;
            if !self.goto(self.audio_start, src) {
                return Err(StreamError::Decode);
            }
        }

        // Gapless trim and duration. LAME tag takes precedence over Apple iTunSMPB.
        let x = &self.xing;
        self.lo = skip;
        self.start = skip;
        self.hi = u64::MAX;
        if lame && frames > 0 && self.joined == 0 {
            let total = frames.saturating_mul(spf);
            self.hi = total
                .saturating_add(DECODER_DELAY)
                .saturating_sub(u64::from(x.padding));
            self.duration = self.hi.min(total).saturating_sub(skip);
            self.duration_kind = DURATION_EXACT;
        } else if let Some(itun) =
            itunsmpb.filter(|_| !lame && self.joined == 0 && h.layer == Layer::III)
        {
            self.lo = u64::from(itun.delay).saturating_add(DECODER_DELAY);
            self.start = self.lo;
            self.hi = self.lo.saturating_add(itun.length);
            self.duration = itun.length;
            self.duration_kind = DURATION_EXACT;
        } else if frames > 0 && self.joined == 0 {
            let total = frames.saturating_mul(spf);
            self.duration = total;
            self.duration_kind = DURATION_EXACT;
        } else if seekable && self.mean_bitrate > 0 {
            let bytes = self.audio_end.saturating_sub(self.audio_start);
            let bits = bytes.saturating_mul(8).saturating_mul(u64::from(self.rate));
            self.duration = (bits / u64::from(self.mean_bitrate).max(1)).saturating_sub(skip);
            self.duration_kind = DURATION_ESTIMATED;
        }
        Ok(())
    }

    /// Finds the next frame in the window and leaves it at the window's start.
    ///
    /// Zero bytes before it are skipped silently; a non-zero byte skipped drops the bit
    /// reservoir and makes the next frame need confirming (SPEC 6.1, Read). While `opening`,
    /// every frame is confirmed, none is compared with the first frame, and the search ends
    /// 65,536 bytes in. `after_junk` starts the search as if junk had been skipped, so the first
    /// frame must be confirmed (the seek's search). Otherwise frames not compatible with the first are consumed, counted
    /// and the reservoir is dropped.
    #[inline(never)]
    #[optimize(size)]
    fn locate(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        opening: bool,
        after_junk: bool,
    ) -> Located {
        let mut spent: u64 = 0;
        let mut junk = after_junk;
        loop {
            if self.window.data(win).len() < LOOKAHEAD {
                self.window.fill(win, src);
            }
            let data = self.window.data(win);
            let Some((at, h)) = find_frame(data) else {
                // No header starts here, but one may start in the last 3 bytes. With 3 or
                // fewer bytes held, even after the fill above, the input has ended.
                let end = data.len() <= 3;
                let n = if end { data.len() } else { data.len() - 3 };
                #[cfg(feature = "work")]
                self.count_search(data.len().saturating_sub(3), data.get(..n).unwrap_or(&[]));
                if data.get(..n).is_some_and(|s| s.iter().any(|&b| b != 0)) {
                    junk = true;
                    self.dec.drop_reservoir();
                }
                self.window.consume(n);
                spent = spent.saturating_add(n as u64);
                if end || (opening && spent >= FIRST_FRAME_SCAN) {
                    return Located::End;
                }
                continue;
            };
            #[cfg(feature = "work")]
            self.count_search(at + 1, data.get(..at).unwrap_or(&[]));
            if data.get(..at).is_some_and(|s| s.iter().any(|&b| b != 0)) {
                junk = true;
                self.dec.drop_reservoir();
            }
            self.window.consume(at);
            spent = spent.saturating_add(at as u64);
            if opening && spent.saturating_add(4) > FIRST_FRAME_SCAN {
                return Located::End;
            }
            if opening || junk {
                if !self.confirm(win, src, &h) {
                    #[cfg(feature = "work")]
                    {
                        self.work.cands += 1;
                    }
                    // The candidate's first byte is junk; the search goes on after it.
                    self.window.consume(1);
                    spent = spent.saturating_add(1);
                    junk = true;
                    self.dec.drop_reservoir();
                    continue;
                }
            } else if self.window.data(win).len() < h.frame_len {
                self.window.fill(win, src);
                if self.window.data(win).len() < h.frame_len {
                    // Dropped: cut off by the end.
                    #[cfg(feature = "work")]
                    {
                        self.work.frames += 1;
                    }
                    return Located::Cut;
                }
            }
            if !opening && !parse_header(self.first).is_ok_and(|f| compatible(&f, &h)) {
                self.window.consume(h.frame_len);
                self.dec.drop_reservoir();
                self.skipped = self.skipped.saturating_add(1);
                #[cfg(feature = "work")]
                {
                    self.work.frames += 1;
                }
                if self.plc_enabled != 0 && self.reset == 0 {
                    return Located::Incompatible;
                }
                self.drop_slot();
                // Skipped non-zero bytes: the next frame needs confirming (SPEC "After junk").
                junk = true;
                continue;
            }
            return Located::Frame(h.frame_len);
        }
    }

    /// Whether the frame `h` at the window's start is confirmed (SPEC 6.1, Open step 3), reading
    /// ahead as far as that needs.
    #[inline(never)]
    #[optimize(size)]
    fn confirm(&mut self, win: &mut [u8], src: &mut dyn Source, h: &Header) -> bool {
        // `fill` keeps the position: only bytes before it are compacted away.
        let pos = self.window.pos();
        self.runs.drop_before(pos);
        let mut seen = 0;
        loop {
            let data = self.window.data(win);
            let have = data.len();
            if let Some(c) = confirmed(data, h, Last::More, pos, &mut self.runs, &mut seen) {
                return c;
            }
            if have >= win.len() {
                return confirmed(data, h, Last::Full, pos, &mut self.runs, &mut seen)
                    .unwrap_or(false);
            }
            self.window.fill(win, src);
            let data = self.window.data(win);
            if data.len() <= have {
                return confirmed(data, h, Last::End, pos, &mut self.runs, &mut seen)
                    .unwrap_or(false);
            }
        }
    }

    /// Work counting: a sync search that visited `visited` positions, then the junk check of the
    /// `skipped` bytes before its result, which reads up to the first non-zero byte.
    #[cfg(feature = "work")]
    fn count_search(&mut self, visited: usize, skipped: &[u8]) {
        let read = skipped
            .iter()
            .position(|&b| b != 0)
            .map_or(skipped.len(), |i| i + 1);
        self.work.scan += (visited + read) as u64;
    }

    /// Samples per channel written to `pcm` (interleaved; capacity = `pcm.len()` / channels):
    /// at most one frame's, 0 at the end.
    pub fn read(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        pcm: &mut [i16],
    ) -> Result<usize, StreamError> {
        #[cfg(feature = "work")]
        self.begin_work();
        match self.state {
            OPEN => {}
            FAILED => return Err(StreamError::Decode),
            _ => return Err(StreamError::Arg),
        }
        let ch = usize::from(self.channels).max(1);
        let cap = pcm.len() / ch;
        if cap == 0 || win.len() < Self::MIN_WINDOW {
            return Err(StreamError::Arg);
        }
        loop {
            if self.pcm_at < self.pcm_n {
                let k = ((self.pcm_n - self.pcm_at) as usize).min(cap);
                let from = (self.pcm_at as usize).saturating_mul(ch);
                let count = k * ch;
                let src_pcm = self.pcm.get(from..from.saturating_add(count));
                let (Some(s), Some(d)) = (src_pcm, pcm.get_mut(..count)) else {
                    self.state = FAILED;
                    return Err(StreamError::Decode);
                };
                for (d, s) in d.iter_mut().zip(s) {
                    *d = *s;
                }
                self.pcm_at += k as u32;
                self.next += k as u64;
                return Ok(k);
            }
            if self.done != 0 {
                return Ok(0);
            }
            self.step(win, src);
        }
    }

    /// Decodes or drops the next frame; sets `done` at the end.
    #[inline(never)]
    fn step(&mut self, win: &mut [u8], src: &mut dyn Source) {
        let after_junk = self.need_confirm != 0;
        self.need_confirm = 0;
        match self.locate(win, src, false, after_junk) {
            Located::End => self.done = 1,
            Located::Cut => {
                self.skipped = self.skipped.saturating_add(1);
                if self.plc_enabled != 0 && self.reset == 0 {
                    self.conceal_frame();
                }
                self.done = 1;
            }
            Located::Incompatible => {
                self.need_confirm = 1;
                self.conceal_frame();
            }
            Located::Frame(len) => {
                let Some(frame) = self.window.data(win).get(..len) else {
                    self.done = 1;
                    return;
                };
                let d = self.dec.decode_frame(frame, &mut self.pcm);
                #[cfg(feature = "work")]
                {
                    // Decoded or dropped; the frame decoder's own sync search visits its start.
                    self.work.frames += 1;
                    self.work.scan += self.dec.work().scan;
                }
                self.window.consume(len.max(1));
                match d.result {
                    Ok((n, _)) => {
                        self.seen_good = 1;
                        if self.plc_enabled != 0 {
                            self.plc_on_good(n);
                        }
                        self.frame_decoded(n as u64);
                    }
                    Err(_) => {
                        if self.reset == 0 {
                            self.skipped = self.skipped.saturating_add(1);
                        }
                        if self.seen_good == 0 && self.reset == 0 && self.dec.last_starved() {
                            self.mute_frame();
                            if self.plc_enabled != 0 {
                                self.plc_fade_in = 1;
                                self.plc_dropped = self.plc_dropped.saturating_add(1);
                            }
                        } else if self.plc_enabled != 0 && self.reset == 0 {
                            self.conceal_frame();
                        } else {
                            self.drop_slot();
                        }
                    }
                }
            }
        }
    }

    /// Emits a silent frame (used for initial mid-stream Layer III reservoir starvation so
    /// frames 0..N before the reservoir fills stay aligned on the sample timeline).
    #[inline(never)]
    #[optimize(size)]
    fn mute_frame(&mut self) {
        let n = (self.spf as usize).min(PCM_SAMPLES);
        let total = n.saturating_mul(usize::from(self.channels).max(1));
        if let Some(buf) = self.pcm.get_mut(..total) {
            buf.fill(0);
        }
        self.frame_decoded(u64::from(self.spf));
    }

    /// Optional PLC: smooth 256-sample decay from `plc_last` to silence on the first dropped
    /// frame, then silence on consecutive dropped frames, keeping sample timing continuous.
    #[inline(never)]
    #[optimize(size)]
    fn conceal_frame(&mut self) {
        let n = (self.spf as usize).min(PCM_SAMPLES);
        let ch = usize::from(self.channels).min(2);
        let total = n.saturating_mul(ch);
        if let Some(buf) = self.pcm.get_mut(..total) {
            buf.fill(0);
        }
        if self.plc_dropped == 0 && ch > 0 {
            let ramp = n.min(256);
            for (i, frame) in self.pcm.chunks_exact_mut(ch).take(ramp).enumerate() {
                let gain = 256 - i as i32;
                for (c, s) in frame.iter_mut().enumerate() {
                    if let Some(&last) = self.plc_last.get(c) {
                        *s = ((i32::from(last) * gain) >> 8) as i16;
                    }
                }
            }
            self.plc_last = [0; 2];
        }
        self.plc_dropped = self.plc_dropped.saturating_add(1);
        self.plc_fade_in = 1;
        self.frame_decoded(u64::from(self.spf));
    }

    /// Optional PLC: ramps in a valid frame over 128 samples after concealment and updates
    /// `plc_last` with its final sample per channel.
    #[inline(never)]
    #[optimize(size)]
    fn plc_on_good(&mut self, n: usize) {
        let ch = usize::from(self.channels).min(2);
        if ch == 0 || n == 0 {
            return;
        }
        if self.plc_fade_in != 0 {
            let ramp = n.min(128);
            for (i, frame) in self.pcm.chunks_exact_mut(ch).take(ramp).enumerate() {
                let gain = i as i32;
                for s in frame.iter_mut() {
                    *s = ((i32::from(*s) * gain) >> 7) as i16;
                }
            }
            self.plc_fade_in = 0;
            self.plc_dropped = 0;
        }
        let last_off = (n - 1).saturating_mul(ch);
        for c in 0..ch {
            if let (Some(dst), Some(&src)) = (self.plc_last.get_mut(c), self.pcm.get(last_off + c))
            {
                *dst = src;
            }
        }
    }

    /// A frame consumed without output (damaged or incompatible) still takes its slot in the
    /// numbering, so the trim, `tell` and seeks agree with a clean decode (SPEC 6.1, open step 4).
    fn drop_slot(&mut self) {
        self.decoded = self.decoded.saturating_add(u64::from(self.spf));
        self.next = self.decoded.min(self.hi);
        if self.decoded >= self.hi {
            self.done = 1;
        }
    }

    /// Applies the gapless trim to the frame of `n` samples per channel just decoded into `pcm`.
    fn frame_decoded(&mut self, n: u64) {
        self.reset = 0;
        let base = self.decoded;
        self.decoded = base.saturating_add(n);
        let from = self.start.saturating_sub(base).min(n);
        let to = self.hi.saturating_sub(base).min(n).max(from);
        self.pcm_at = from as u32;
        self.pcm_n = to as u32;
        self.next = base + from;
        if self.decoded >= self.hi {
            self.done = 1;
        }
    }

    /// Moves to output position `sample` (SPEC 6.1, Seek): clamped to the duration, then
    /// pre-rolled from the byte map and discarded up to the target. `Unsupported` on a
    /// forward-only source; a source failure is `Decode` and sticks.
    #[inline(never)]
    #[optimize(size)]
    pub fn seek(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        sample: u64,
    ) -> Result<(), StreamError> {
        #[cfg(feature = "work")]
        self.begin_work();
        match self.state {
            OPEN => {}
            FAILED => return Err(StreamError::Decode),
            _ => return Err(StreamError::Arg),
        }
        if win.len() < Self::MIN_WINDOW {
            return Err(StreamError::Arg);
        }
        if self.audio_end == 0 {
            return Err(StreamError::Unsupported);
        }
        let r = self.seek_to(win, src, sample);
        if r.is_err() {
            self.state = FAILED;
        }
        r
    }

    #[inline(never)]
    #[optimize(size)]
    fn seek_to(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        sample: u64,
    ) -> Result<(), StreamError> {
        let sample = self.duration().map_or(sample, |d| sample.min(d));
        self.dec.reset();
        (self.pcm_at, self.pcm_n, self.done, self.reset) = (0, 0, 0, 1);
        (
            self.plc_dropped,
            self.plc_fade_in,
            self.need_confirm,
            self.plc_last,
        ) = (0, 0, 0, [0; 2]);
        if sample == 0 {
            self.reset = 0;
            self.seen_good = 0;
            // Back to the state just after open.
            if !self.goto(self.audio_start, src) {
                return Err(StreamError::Decode);
            }
            (self.decoded, self.next, self.start, self.skipped) = (0, 0, self.lo, 0);
            return Ok(());
        }
        self.seen_good = 1;
        let spf = u64::from(self.spf).max(1);
        let t = sample.saturating_add(self.lo);
        let off = self.map_offset(t.saturating_sub(spf.saturating_mul(10)));
        if !self.goto(off, src) {
            return Err(StreamError::Decode);
        }
        let counted = self.skipped;
        self.start = t;
        // The search confirms its frame as after junk and has no byte limit (R14b).
        match self.locate(win, src, false, true) {
            Located::Frame(_) => {
                // The floor bounds the walk to 21 frames, whatever the map says (R14a).
                let k = self
                    .landing_index(self.window.pos())
                    .max((t / spf).saturating_sub(20));
                self.decoded = k.saturating_mul(spf);
                self.done = 0;
                // Pre-roll: whole frames before the one holding t are decoded and dropped.
                while self.decoded.saturating_add(spf) <= t && self.done == 0 {
                    self.step(win, src);
                }
            }
            _ => {
                self.done = 1;
                self.decoded = t.min(self.hi);
            }
        }
        // The pre-roll's frames are not counted, nor is any of its output kept.
        self.skipped = counted;
        (self.pcm_at, self.pcm_n) = (0, 0);
        self.next = self.decoded.max(t);
        Ok(())
    }

    /// Header-only scan for the next compatible frame in `audio_start..audio_end`, without
    /// touching `dec` or `skipped`. Returns `Some((offset, frame_len))` or `None` at the end.
    #[inline(never)]
    #[optimize(size)]
    fn next_index_frame(&mut self, win: &mut [u8], src: &mut dyn Source) -> Option<(u64, usize)> {
        let first_h = parse_header(self.first).ok()?;
        let mut junk = false;
        loop {
            if !junk {
                if self.window.data(win).len() < 4 {
                    self.window.fill(win, src);
                }
                let data = self.window.data(win);
                if let Some(w) = data.get(..4).and_then(|b| <[u8; 4]>::try_from(b).ok())
                    && let Ok(h) = parse_header(w)
                    && compatible(&first_h, &h)
                {
                    let pos = self.window.pos();
                    if pos.saturating_add(h.frame_len as u64) <= self.audio_end {
                        #[cfg(feature = "work")]
                        {
                            self.work.frames += 1;
                        }
                        return Some((pos, h.frame_len));
                    }
                    return None;
                }
            }
            if self.window.data(win).len() < LOOKAHEAD {
                self.window.fill(win, src);
            }
            let data = self.window.data(win);
            let Some((at, h)) = find_frame(data) else {
                let end = data.len() <= 3;
                let n = if end { data.len() } else { data.len() - 3 };
                #[cfg(feature = "work")]
                self.count_search(data.len().saturating_sub(3), data.get(..n).unwrap_or(&[]));
                if data.get(..n).is_some_and(|s| s.iter().any(|&b| b != 0)) {
                    junk = true;
                }
                self.window.consume(n);
                if end {
                    return None;
                }
                continue;
            };
            #[cfg(feature = "work")]
            self.count_search(at + 1, data.get(..at).unwrap_or(&[]));
            if data.get(..at).is_some_and(|s| s.iter().any(|&b| b != 0)) {
                junk = true;
            }
            self.window.consume(at);
            if junk && !self.confirm(win, src, &h) {
                #[cfg(feature = "work")]
                {
                    self.work.cands += 1;
                }
                self.window.consume(1);
                continue;
            }
            let pos = self.window.pos();
            if pos.saturating_add(h.frame_len as u64) > self.audio_end {
                return None;
            }
            #[cfg(feature = "work")]
            {
                self.work.frames += 1;
            }
            if !compatible(&first_h, &h) {
                if !self.window.skip(h.frame_len as u64, win, src) {
                    return None;
                }
                junk = true;
                continue;
            }
            return Some((pos, h.frame_len));
        }
    }

    /// Scans frame headers from `audio_start` to `audio_end` into a caller-allocated `entries`
    /// buffer (zero heap allocation). If the track has more frames than `entries.len()`, entries
    /// are compacted in place by power-of-2 stride so the full file is covered uniformly.
    ///
    /// Upgrades `duration()` to `DURATION_EXACT` using the exact scanned frame count (respecting
    /// active LAME/`iTunSMPB` trim), restores the stream position, and returns the number of
    /// entries populated. Requires a seekable source (`Unsupported` on forward-only sources).
    #[inline(never)]
    #[optimize(size)]
    pub fn build_index(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        entries: &mut [SeekEntry],
    ) -> Result<usize, StreamError> {
        #[cfg(feature = "work")]
        self.begin_work();
        match self.state {
            OPEN => {}
            FAILED => return Err(StreamError::Decode),
            _ => return Err(StreamError::Arg),
        }
        if win.len() < Self::MIN_WINDOW || entries.is_empty() {
            return Err(StreamError::Arg);
        }
        if self.audio_end == 0 {
            return Err(StreamError::Unsupported);
        }
        let at_start = self.decoded == 0
            && self.pcm_at == 0
            && self.pcm_n == 0
            && self.done == 0
            && self.next == 0;
        let saved_tell = self.tell();
        let saved_skipped = self.skipped;

        self.window.set_limit(Some(self.audio_end));
        if !self.goto(self.audio_start, src) {
            self.state = FAILED;
            return Err(StreamError::Decode);
        }

        let cap = entries.len();
        let mut count = 0usize;
        let mut mask: u64 = 0; // power-of-2 stride - 1 (0, 1, 3, 7, ...)
        let mut frame_idx: u64 = 0;
        while let Some((off, flen)) = self.next_index_frame(win, src) {
            if frame_idx & mask == 0 {
                if count == cap && cap >= 2 {
                    let mut w = 0usize;
                    let mut r = 0usize;
                    while r < count {
                        if let Some(&e) = entries.get(r)
                            && let Some(dst) = entries.get_mut(w)
                        {
                            *dst = e;
                        }
                        w += 1;
                        r += 2;
                    }
                    count = w;
                    mask = (mask << 1) | 1;
                }
                if frame_idx & mask == 0 && count < cap {
                    if let Some(dst) = entries.get_mut(count) {
                        *dst = SeekEntry {
                            offset: off,
                            frame: frame_idx,
                        };
                    }
                    count += 1;
                }
            }
            frame_idx = frame_idx.saturating_add(1);
            if !self.window.skip(flen as u64, win, src) {
                break;
            }
        }

        if frame_idx > 0 {
            let total = frame_idx.saturating_mul(u64::from(self.spf));
            self.duration = if self.hi != u64::MAX {
                self.hi.min(total).saturating_sub(self.lo)
            } else {
                total.saturating_sub(self.lo)
            };
            self.duration_kind = DURATION_EXACT;
        }

        if at_start {
            if !self.goto(self.audio_start, src) {
                self.state = FAILED;
                return Err(StreamError::Decode);
            }
        } else {
            let r = self.seek_indexed_to(win, src, entries.get(..count).unwrap_or(&[]), saved_tell);
            self.skipped = saved_skipped;
            if let Err(e) = r {
                self.state = FAILED;
                return Err(e);
            }
        }
        Ok(count)
    }

    /// Sample-exact seek using a VBR frame index built by `Stream::build_index`. Falls back to
    /// `Stream::seek` when `index` is empty or `sample == 0`.
    #[inline(never)]
    #[optimize(size)]
    pub fn seek_indexed(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        index: &[SeekEntry],
        sample: u64,
    ) -> Result<(), StreamError> {
        #[cfg(feature = "work")]
        self.begin_work();
        match self.state {
            OPEN => {}
            FAILED => return Err(StreamError::Decode),
            _ => return Err(StreamError::Arg),
        }
        if win.len() < Self::MIN_WINDOW {
            return Err(StreamError::Arg);
        }
        if self.audio_end == 0 {
            return Err(StreamError::Unsupported);
        }
        let r = if index.is_empty() || sample == 0 {
            self.seek_to(win, src, sample)
        } else {
            self.seek_indexed_to(win, src, index, sample)
        };
        if r.is_err() {
            self.state = FAILED;
        }
        r
    }

    #[inline(never)]
    #[optimize(size)]
    fn seek_indexed_to(
        &mut self,
        win: &mut [u8],
        src: &mut dyn Source,
        index: &[SeekEntry],
        sample: u64,
    ) -> Result<(), StreamError> {
        let sample = self.duration().map_or(sample, |d| sample.min(d));
        if sample == 0 {
            return self.seek_to(win, src, 0);
        }
        self.dec.reset();
        (self.pcm_at, self.pcm_n, self.done, self.reset) = (0, 0, 0, 1);
        (
            self.plc_dropped,
            self.plc_fade_in,
            self.need_confirm,
            self.plc_last,
        ) = (0, 0, 0, [0; 2]);
        self.seen_good = 1;

        let spf = u64::from(self.spf).max(1);
        let t = sample.saturating_add(self.lo);
        let target_frame = t / spf;
        let want_frame = target_frame.saturating_sub(10);

        // Panic-free binary search for the last entry with `entry.frame <= want_frame`.
        let (mut lo, mut hi) = (0usize, index.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if index.get(mid).is_some_and(|e| e.frame <= want_frame) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let (start_off, mut cur_frame) = match lo.checked_sub(1).and_then(|i| index.get(i)) {
            Some(e) if e.offset >= self.audio_start && e.offset <= self.audio_end => {
                (e.offset, e.frame)
            }
            _ => (self.audio_start, 0),
        };
        if !self.goto(start_off, src) {
            return Err(StreamError::Decode);
        }
        let counted = self.skipped;
        self.start = t;

        // Walk frame headers (no decoding) to reach `want_frame` exactly.
        let mut eof_hit = false;
        while cur_frame < want_frame {
            let Some((_, flen)) = self.next_index_frame(win, src) else {
                eof_hit = true;
                break;
            };
            if !self.window.skip(flen as u64, win, src) {
                eof_hit = true;
                break;
            }
            cur_frame = cur_frame.saturating_add(1);
        }

        if eof_hit {
            self.done = 1;
            self.decoded = t.min(self.hi);
        } else {
            self.decoded = cur_frame.saturating_mul(spf);
            self.done = 0;
            while self.decoded.saturating_add(spf) <= t && self.done == 0 {
                self.step(win, src);
            }
        }
        self.skipped = counted;
        (self.pcm_at, self.pcm_n) = (0, 0);
        self.next = self.decoded.max(t);
        Ok(())
    }

    /// Whether the Xing table maps positions (SPEC 6.1, Seek): a `Xing` tag with a TOC and
    /// non-zero F and B.
    fn toc_map(&self) -> bool {
        let x = &self.xing;
        self.has_tag != 0 && x.vbr && x.has_toc && x.frames > 0 && x.bytes > 0
    }

    /// B less the tag frame: the audio bytes the table's fractions are read against (R12).
    fn audio_bytes(&self) -> u64 {
        u64::from(self.xing.bytes).saturating_sub(self.audio_start.saturating_sub(self.tag_off))
    }

    /// The table entry `i`, with entry 100 (and beyond) taken as 256.
    fn toc_at(&self, i: usize) -> u64 {
        self.xing.toc.get(i).map_or(256, |&v| u64::from(v))
    }

    /// Bytes of the constant bitrate map for `n` decoded samples.
    fn rate_bytes(&self, n: u64) -> u64 {
        n.saturating_mul(u64::from(self.mean_bitrate)) / (8 * u64::from(self.rate)).max(1)
    }

    /// Decoded samples for `n` bytes of the constant bitrate map.
    fn rate_samples(&self, n: u64) -> u64 {
        n.saturating_mul(8 * u64::from(self.rate)) / u64::from(self.mean_bitrate).max(1)
    }

    /// The byte offset of decoded position `x`, clamped to the audio range (SPEC 6.1, Seek).
    #[inline(never)]
    #[optimize(size)]
    fn map_offset(&self, x: u64) -> u64 {
        let raw = if self.toc_map() {
            let full = u64::from(self.xing.frames)
                .saturating_mul(u64::from(self.spf))
                .max(1);
            let b = u64::from(self.xing.bytes);
            if x > full {
                self.tag_off
                    .saturating_add(b)
                    .saturating_add(self.rate_bytes(x - full))
            } else {
                // Percent p = x * 100 / full, interpolated in 16-bit fixed point.
                let p100 = x.saturating_mul(100);
                let i = (p100 / full) as usize;
                let frac = (p100 % full).saturating_mul(65_536) / full;
                let (t0, t1) = (self.toc_at(i) as i64, self.toc_at(i + 1) as i64);
                let fp = (t0 * 65_536 + (t1 - t0) * frac as i64).max(0) as u64;
                self.audio_start
                    .saturating_add(fp.saturating_mul(self.audio_bytes()) >> 24)
            }
        } else {
            self.audio_start.saturating_add(self.rate_bytes(x))
        };
        raw.max(self.audio_start).min(self.audio_end)
    }

    /// The frame index of the frame at offset `off` (SPEC 6.1, Seek, landing index).
    #[inline(never)]
    #[optimize(size)]
    fn landing_index(&self, off: u64) -> u64 {
        let spf = u64::from(self.spf).max(1);
        if self.cbr != 0 {
            let num = off
                .saturating_sub(self.audio_start)
                .saturating_mul(8 * u64::from(self.rate));
            let den = spf.saturating_mul(u64::from(self.mean_bitrate)).max(1);
            return num.saturating_add(den / 2) / den;
        }
        let x = if self.toc_map() {
            let full = u64::from(self.xing.frames).saturating_mul(spf).max(1);
            let b = u64::from(self.xing.bytes);
            let end = self.tag_off.saturating_add(b);
            if off >= end {
                full.saturating_add(self.rate_samples(off - end))
            } else {
                // The table position, in 1/256 of the audio bytes, as 24-bit fixed point; then percent.
                let v = (off.saturating_sub(self.audio_start) << 24) / self.audio_bytes().max(1);
                let mut p_fp = v * 100 / 256;
                for i in 0..100 {
                    let (a, c) = (self.toc_at(i) * 65_536, self.toc_at(i + 1) * 65_536);
                    if v >= a && v < c {
                        p_fp = i as u64 * 65_536 + (v - a) * 65_536 / (c - a).max(1);
                        break;
                    }
                }
                (p_fp * (full / 100) + p_fp * (full % 100) / 100) >> 16
            }
        } else {
            self.rate_samples(off.saturating_sub(self.audio_start))
        };
        x.saturating_add(spf / 2) / spf
    }

    pub fn channels(&self) -> u8 {
        if self.state == CLOSED {
            0
        } else {
            self.channels
        }
    }

    pub fn rate(&self) -> u32 {
        if self.state == CLOSED { 0 } else { self.rate }
    }

    /// Length in output samples, if known.
    pub fn duration(&self) -> Option<u64> {
        (self.state != CLOSED && self.duration_kind != DURATION_NONE).then_some(self.duration)
    }

    pub fn duration_exact(&self) -> bool {
        self.state != CLOSED && self.duration_kind == DURATION_EXACT
    }

    /// The output position of the next sample `read` returns.
    pub fn tell(&self) -> u64 {
        if self.state == CLOSED {
            0
        } else {
            self.next.saturating_sub(self.lo)
        }
    }

    /// Frames dropped as damaged, incompatible or cut off by the end (SPEC 6.1, Read).
    pub fn skipped_frames(&self) -> u32 {
        if self.state == CLOSED {
            0
        } else {
            self.skipped
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::source::MemorySource;
    use super::*;
    use std::boxed::Box;
    use std::vec::Vec;
    use std::{println, vec};

    /// xorshift64.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn range(&mut self, lo: usize, hi: usize) -> usize {
            lo + self.below(hi - lo + 1)
        }
    }

    /// Delivers at most `sizes[k]` bytes on the k-th read, cycling.
    struct Chunked<'a> {
        inner: MemorySource<'a>,
        sizes: &'static [usize],
        k: usize,
    }

    impl Source for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> usize {
            let n = buf.len().min(self.sizes[self.k % self.sizes.len()]);
            self.k += 1;
            self.inner.read(&mut buf[..n])
        }
        fn len(&self) -> Option<u64> {
            self.inner.len()
        }
        fn seek(&mut self, pos: u64) -> bool {
            self.inner.seek(pos)
        }
    }

    const WHOLE: &[usize] = &[usize::MAX];
    const ONE: &[usize] = &[1];
    const RAGGED: &[usize] = &[1, 7, 3, 4096, 2];

    /// A valid header: of `family` (version, layer, sample rate and mode bytes) with a random
    /// bitrate and padding, or wholly random.
    fn header(rng: &mut Rng, family: Option<[u8; 4]>) -> [u8; 4] {
        loop {
            let w = match family {
                Some(f) => [
                    0xFF,
                    f[1],
                    (rng.range(1, 14) as u8) << 4 | (f[2] & 0x0C) | (rng.below(2) as u8) << 1,
                    f[3],
                ],
                None => {
                    let version = [0u8, 2, 3][rng.below(3)];
                    let b1 =
                        0xE0 | version << 3 | (rng.range(1, 3) as u8) << 1 | rng.below(2) as u8;
                    let b2 = (rng.range(1, 14) as u8) << 4
                        | (rng.below(3) as u8) << 2
                        | (rng.below(2) as u8) << 1;
                    [0xFF, b1, b2, (rng.below(4) as u8) << 6]
                }
            };
            if parse_header(w).is_ok() {
                return w;
            }
        }
    }

    /// Zero runs of 1 to 6,000 bytes, short non-zero runs and headers of every length class (half
    /// of one family, so that some candidates are confirmed); sometimes ending in zeros.
    fn input(rng: &mut Rng) -> Vec<u8> {
        let family = header(rng, None);
        let len = rng.range(4_000, 40_000);
        let mut v = Vec::new();
        while v.len() < len {
            match rng.below(10) {
                0 | 1 => {
                    let n = match rng.below(10) {
                        0..=5 => rng.range(1, 63),
                        6..=8 => rng.range(64, 600),
                        _ => rng.range(600, 6_000),
                    };
                    v.extend(core::iter::repeat_n(0, n));
                }
                2..=4 => {
                    for _ in 0..rng.range(1, 8) {
                        v.push(rng.range(1, 255) as u8);
                    }
                }
                _ => {
                    let f = (rng.below(2) == 0).then_some(family);
                    v.extend_from_slice(&header(rng, f));
                }
            }
        }
        if rng.below(3) == 0 {
            v.extend(core::iter::repeat_n(0, rng.range(1, 6_000)));
        }
        v
    }

    /// SPEC 6.1 Open step 3 by a plain scan of `data`, with no memory of earlier scans.
    fn plain(data: &[u8], h: &Header, last: Last) -> Option<bool> {
        let Some(rest) = data.get(h.frame_len..) else {
            return if last == Last::More {
                None
            } else {
                Some(false)
            };
        };
        let next = &rest[rest.iter().take_while(|&&b| b == 0).count()..];
        if next.is_empty() {
            return if last == Last::More { None } else { Some(true) };
        }
        match next.get(..4) {
            Some(w) => Some(parse_header(w.try_into().unwrap()).is_ok_and(|n| compatible(h, &n))),
            None => match last {
                Last::More => None,
                Last::Full => Some(true),
                Last::End => Some(false),
            },
        }
    }

    /// `Stream::confirm` with `plain` in place of the zero-run memory.
    fn confirm_plain(w: &mut Window, win: &mut [u8], src: &mut dyn Source, h: &Header) -> bool {
        loop {
            let have = w.data(win).len();
            if let Some(c) = plain(w.data(win), h, Last::More) {
                return c;
            }
            if have >= win.len() {
                return plain(w.data(win), h, Last::Full).unwrap_or(false);
            }
            w.fill(win, src);
            if w.data(win).len() <= have {
                return plain(w.data(win), h, Last::End).unwrap_or(false);
            }
        }
    }

    /// What `walk` saw: candidates, those confirmed, those undecided at the first look (zeros or
    /// a cut header at the end of what is held), those whose look-ahead lands in a remembered run
    /// and in an open one, and the most runs ever held.
    #[derive(Default)]
    struct Stats {
        total: usize,
        accepted: usize,
        undecided: usize,
        in_run: usize,
        in_open: usize,
        most: usize,
    }

    /// How `walk` seeks: now and then near the current offset, or once, to `to`, when the search
    /// first reaches `at`.
    #[derive(Clone, Copy)]
    enum Seeks {
        Random,
        Back { at: u64, to: u64 },
    }

    /// Searches `data` as `locate` does and confirms every candidate twice, through `confirm` and
    /// through `confirm_plain`, the two windows advancing in step and seeking as `seeks` says; the
    /// answers must be equal, and at most 47 runs held.
    fn walk(
        data: &[u8],
        window: usize,
        sizes: &'static [usize],
        limit: Option<u64>,
        seeks: Seeks,
        rng: &mut Rng,
        st: &mut Stats,
    ) {
        let mut seeks = Some(seeks);
        let (mut win_a, mut win_b) = (vec![0u8; window], vec![0u8; window]);
        let mut src_a = Chunked {
            inner: MemorySource::new(data),
            sizes,
            k: 0,
        };
        let mut src_b = Chunked {
            inner: MemorySource::new(data),
            sizes,
            k: 0,
        };
        let mut s = Box::new(Stream::default());
        s.window.reset_at(0);
        s.window.set_limit(limit);
        let mut b = Window::default();
        b.set_limit(limit);
        loop {
            if s.window.data(&win_a).len() < LOOKAHEAD {
                s.window.fill(&mut win_a, &mut src_a);
                b.fill(&mut win_b, &mut src_b);
            }
            assert_eq!(
                (s.window.pos(), s.window.data(&win_a)),
                (b.pos(), b.data(&win_b))
            );
            let data_a = s.window.data(&win_a);
            let Some((at, h)) = find_frame(data_a) else {
                let n = data_a.len().saturating_sub(3);
                if data_a.len() <= 3 {
                    break;
                }
                s.window.consume(n);
                b.consume(n);
                continue;
            };
            s.window.consume(at);
            b.consume(at);
            let pos = s.window.pos();
            let at = pos + h.frame_len as u64;
            st.undecided += usize::from(plain(b.data(&win_b), &h, Last::More).is_none());
            if let Some(k) = s
                .runs
                .live()
                .iter()
                .position(|r| r.end > pos && r.start <= at && at < r.end)
            {
                st.in_run += 1;
                st.in_open += usize::from(s.runs.is_open(k));
            }
            let got = s.confirm(&mut win_a, &mut src_a, &h);
            st.most = st.most.max(s.runs.live().len());
            assert!(st.most <= 47, "{} runs held", st.most);
            let want = confirm_plain(&mut b, &mut win_b, &mut src_b, &h);
            assert_eq!(
                got, want,
                "window {window}, reads {sizes:?}: candidate at {pos}, {h:?}"
            );
            st.total += 1;
            st.accepted += usize::from(got);
            let held = s.window.data(&win_a).len();
            let step = if got && rng.below(2) == 0 && held >= h.frame_len {
                h.frame_len
            } else {
                1
            };
            s.window.consume(step);
            b.consume(step);
            let to = match seeks {
                // Both windows move to an offset near the current one.
                Some(Seeks::Random) if rng.below(100) == 0 => {
                    let to = s.window.pos().saturating_sub(rng.below(3_000) as u64)
                        + rng.below(3_000) as u64;
                    Some(to.min(data.len() as u64))
                }
                Some(Seeks::Back { at, to }) if s.window.pos() >= at => seeks.take().map(|_| to),
                _ => None,
            };
            if let Some(to) = to {
                assert!(s.goto(to, &mut src_a));
                assert!(src_b.seek(to));
                b.reset_at(to);
            }
        }
    }

    const CONFIGS: [(usize, &[usize]); 6] = [
        (4096, WHOLE),
        (4096, ONE),
        (4096, RAGGED),
        (8192, WHOLE),
        (8192, ONE),
        (8192, RAGGED),
    ];

    /// The zero-run memory changes the cost of confirming, never the answer (SPEC 6.1 Limits):
    /// seeded candidates through `confirm` against a plain scan of the same bytes, over one-byte,
    /// ragged and whole sources, 4,096- and 8,192-byte windows and audio-range limits.
    #[test]
    fn run_table_answers_equal_a_plain_scan() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut st = Stats::default();
        let mut per = [0usize; 6];
        let mut files = 0;
        while per.iter().any(|&n| n < 2_000) {
            let c = files % CONFIGS.len();
            let (window, sizes) = CONFIGS[c];
            files += 1;
            let data = input(&mut rng);
            let limit = (rng.below(4) == 0).then(|| rng.range(data.len() / 2, data.len()) as u64);
            let before = st.total;
            walk(
                &data,
                window,
                sizes,
                limit,
                Seeks::Random,
                &mut rng,
                &mut st,
            );
            per[c] += st.total - before;
        }
        let Stats {
            total,
            accepted,
            undecided,
            in_run,
            in_open,
            most,
        } = st;
        println!("{total} candidates ({accepted} confirmed) in {files} inputs");
        println!(
            "{undecided} undecided at first, {in_run} in a remembered run ({in_open} open); at most {most} runs"
        );
        assert!(
            total >= 10_000 && accepted >= 500,
            "{total} candidates, {accepted} confirmed"
        );
        assert!(
            undecided >= 200 && in_run >= 1_000 && in_open >= 50,
            "{undecided} {in_run} {in_open}"
        );
    }

    /// A header of the longest frame (MPEG-2.5 Layer II, 160 kbit/s, 8 kHz, padded: 2,881 B)
    /// every 65 bytes, 0x01 between them, then from offset 2,881 zero runs of 64 bytes, each ended
    /// by 0x01: header m looks ahead to the start of run m, so 45 runs are live at once, close to
    /// the bound. Twice, 4,000 bytes apart, so that the first fan's runs must be dropped.
    fn fans() -> Vec<u8> {
        let head = [0xFF, 0xE5, 0xEA, 0x00];
        let len = parse_header(head).unwrap().frame_len;
        assert_eq!(len, 2881);
        let mut fan = Vec::new();
        for _ in 0..45 {
            fan.extend_from_slice(&head);
            fan.extend(core::iter::repeat_n(0x01, 61));
        }
        fan.resize(len, 0x01);
        for _ in 0..45 {
            fan.extend(core::iter::repeat_n(0, 64));
            fan.push(0x01);
        }
        let mut v = fan.clone();
        v.extend(core::iter::repeat_n(0x01, 4_000));
        v.extend(fan);
        v.extend(core::iter::repeat_n(0x01, 100));
        v
    }

    /// The fans hold more runs at once than any real input: still at most 47 (the bound of
    /// `docs/bounded-work.md`), and the answers equal a plain scan's. Once straight through, and
    /// once seeking back to the start after the second fan's headers, while its 45 runs lie ahead:
    /// the seek must forget them.
    #[test]
    fn a_fan_of_runs_stays_within_the_bound() {
        let data = fans();
        let second = (data.len() - 100) / 2 + 2_000;
        let mut rng = Rng(7);
        for (window, sizes) in CONFIGS {
            let back = Seeks::Back {
                at: (second + 44 * 65) as u64,
                to: 0,
            };
            for seeks in [
                Seeks::Back {
                    at: u64::MAX,
                    to: 0,
                },
                back,
            ] {
                let mut st = Stats::default();
                walk(&data, window, sizes, None, seeks, &mut rng, &mut st);
                println!(
                    "window {window} reads {sizes:?}: {} candidates, at most {} runs",
                    st.total, st.most
                );
                assert!(st.most >= 45, "{} runs at most", st.most);
            }
        }
    }

    /// A frame followed by 40 zero bytes and the end of the input: the first look (`More`) is
    /// undecided, and the second (`End`) confirms. A run under 64 bytes is not remembered, yet its
    /// zeros are compared once for the candidate, not once per look (SPEC 6.1 Limits: fewer than
    /// 64 bytes per candidate).
    #[cfg(feature = "work")]
    #[test]
    fn a_candidate_compares_each_zero_once() {
        let head = [0xFF, 0xFB, 0x90, 0x00];
        let h = parse_header(head).unwrap();
        let mut data = vec![0x55; h.frame_len];
        data[..4].copy_from_slice(&head);
        data.extend(core::iter::repeat_n(0, 40));
        let mut win = vec![0u8; 4096];
        let mut src = MemorySource::new(&data);
        let mut s = Box::new(Stream::default());
        s.window.reset_at(0);
        s.window.fill(&mut win, &mut src);
        assert!(plain(s.window.data(&win), &h, Last::More).is_none());
        s.begin_work();
        assert!(s.confirm(&mut win, &mut src, &h));
        assert_eq!((s.runs.compared, s.runs.live().len()), (40, 0));
    }

    /// The table never fills (`docs/bounded-work.md`: at most 47 live runs); if it did, the run
    /// farthest ahead would be forgotten and the others kept, in order.
    #[test]
    fn a_full_table_forgets_the_farthest_run() {
        let mut t = Runs::new();
        for k in 0..RUNS as u64 {
            t.insert(
                k as usize,
                Run {
                    start: 1000 * k + 100,
                    end: 1000 * k + 200,
                },
                k % 2 == 1,
            );
        }
        assert_eq!(t.live().len(), RUNS);
        // A run between the first two: the last is forgotten, the rest move up one.
        t.insert(
            1,
            Run {
                start: 500,
                end: 600,
            },
            true,
        );
        assert_eq!(t.live().len(), RUNS);
        assert_eq!((t.live()[1].start, t.is_open(1)), (500, true));
        assert_eq!((t.live()[2].start, t.is_open(2)), (1100, true));
        assert_eq!(t.live()[RUNS - 1].start, 1000 * (RUNS as u64 - 2) + 100);
        assert!(t.live().windows(2).all(|w| w[0].end <= w[1].start));
        // A run past the last one is not remembered.
        t.insert(
            RUNS,
            Run {
                start: 1_000_000,
                end: 1_000_100,
            },
            false,
        );
        assert_eq!(t.live()[RUNS - 1].start, 1000 * (RUNS as u64 - 2) + 100);
        // Runs that end at or before the search position are forgotten, the open bits move along.
        t.drop_before(1200);
        assert_eq!(
            (t.live().len(), t.live()[0].start, t.is_open(0)),
            (RUNS - 3, 2100, false)
        );
        assert_eq!((t.live()[1].start, t.is_open(1)), (3100, true));
    }
}
