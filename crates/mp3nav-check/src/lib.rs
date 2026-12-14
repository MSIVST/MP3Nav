//! The SPEC 7 fuzz oracles (plan 4, task 2): `check_frame` over `Decoder::decode_frame` and
//! `check_stream` over `Stream`, for any input bytes. Both check the per-call rules of SPEC 7
//! and the work invariants of `docs/bounded-work.md` (`Work::check`) on every call; neither may
//! panic, run away (`no end`), or disagree with itself across equivalent runs. `check_stream`
//! additionally checks the read-pattern/capacity identity, seek independence and re-open rules
//! of SPEC 7 (Fuzzing). The fuzz targets in `fuzz/` panic on `Err`; the regress tests replay
//! their reproducers through the same checks on any host.
//!
//! This crate is host- and fuzz-builds only: it enables mp3nav-core's `work` feature, which the
//! ARM build (`-p mp3nav-ffi`) never does.
pub mod settings;

use std::boxed::Box;
use std::vec::Vec;

use mp3nav_core::decoder::{DecodeError, Decoder};
use mp3nav_core::stream::source::Source;
use mp3nav_core::stream::{Stream, StreamError};

pub use settings::{Reads, Settings};

/// How one stream run is driven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params {
    /// Input window bytes.
    pub window: usize,
    /// How the source delivers bytes.
    pub reads: Reads,
    /// Forward-only source (no length, no seeks).
    pub forward: bool,
    /// Samples per channel per `read` call.
    pub capacity: usize,
}

/// A byte source over a slice, delivering bytes whole, one at a time or ragged, and seekable
/// unless made forward-only (both as the host tests' wrappers over `MemorySource`).
struct Src<'a> {
    data: &'a [u8],
    pos: usize,
    reads: Reads,
    step: usize,
    seekable: bool,
}

impl<'a> Src<'a> {
    fn new(data: &'a [u8], reads: Reads, seekable: bool) -> Self {
        Src {
            data,
            pos: 0,
            reads,
            step: 0,
            seekable,
        }
    }
}

impl Source for Src<'_> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let chunk = match self.reads {
            Reads::Whole => buf.len(),
            Reads::One => 1,
            Reads::Ragged => {
                const SIZES: [usize; 5] = [1, 7, 3, 4096, 2];
                let n = SIZES[self.step % SIZES.len()];
                self.step += 1;
                n
            }
        };
        let rest = self.data.get(self.pos..).unwrap_or(&[]);
        let n = chunk.min(buf.len()).min(rest.len());
        if let (Some(d), Some(s)) = (buf.get_mut(..n), rest.get(..n)) {
            d.copy_from_slice(s);
        }
        self.pos += n;
        n
    }

    fn len(&self) -> Option<u64> {
        self.seekable.then_some(self.data.len() as u64)
    }

    fn seek(&mut self, pos: u64) -> bool {
        if !self.seekable {
            return false;
        }
        match usize::try_from(pos) {
            Ok(p) if p <= self.data.len() => {
                self.pos = p;
                true
            }
            _ => false,
        }
    }
}

/// Everything one stream run produces.
#[derive(Debug, PartialEq)]
struct Out {
    open: Result<(), StreamError>,
    channels: u8,
    rate: u32,
    duration: Option<u64>,
    exact: bool,
    pcm: Vec<i16>,
    skipped: u32,
    end: Result<usize, StreamError>,
    tell: u64,
    /// The result of each seek, in order.
    seeks: Vec<Result<(), StreamError>>,
    /// `tell()` right after the last seek (0 without one).
    seek_tell: u64,
    /// Reads right after the last seek: (its result, their PCM, `tell()` after them).
    after_seek: Option<(Result<(), StreamError>, Vec<i16>, u64)>,
}

impl Out {
    /// The identity SPEC 7 compares: open result, channels, rate, duration, PCM, skipped,
    /// end, tell and the seeks' results. The after-seek segment is not part of it: read
    /// chunking (capacity) legitimately changes where its reads end.
    fn same_run(&self, other: &Out) -> bool {
        self.open == other.open
            && self.channels == other.channels
            && self.rate == other.rate
            && self.duration == other.duration
            && self.exact == other.exact
            && self.pcm == other.pcm
            && self.skipped == other.skipped
            && self.end == other.end
            && self.tell == other.tell
            && self.seeks == other.seeks
            && self.seek_tell == other.seek_tell
    }

    /// A one-line summary of where two runs first disagree (never prints the PCM).
    fn diff(&self, other: &Out) -> String {
        for (name, a, b) in [
            (
                "open",
                format!("{:?}", self.open),
                format!("{:?}", other.open),
            ),
            (
                "channels",
                format!("{}", self.channels),
                format!("{}", other.channels),
            ),
            ("rate", format!("{}", self.rate), format!("{}", other.rate)),
            (
                "duration",
                format!("{:?}", self.duration),
                format!("{:?}", other.duration),
            ),
            (
                "exact",
                format!("{}", self.exact),
                format!("{}", other.exact),
            ),
            (
                "skipped",
                format!("{}", self.skipped),
                format!("{}", other.skipped),
            ),
            ("end", format!("{:?}", self.end), format!("{:?}", other.end)),
            ("tell", format!("{}", self.tell), format!("{}", other.tell)),
            (
                "seeks",
                format!("{:?}", self.seeks),
                format!("{:?}", other.seeks),
            ),
            (
                "seek_tell",
                format!("{}", self.seek_tell),
                format!("{}", other.seek_tell),
            ),
        ] {
            if a != b {
                return format!("{name}: {a} != {b}");
            }
        }
        if self.pcm != other.pcm {
            let at = self
                .pcm
                .iter()
                .zip(&other.pcm)
                .position(|(a, b)| a != b)
                .unwrap_or_else(|| self.pcm.len().min(other.pcm.len()));
            return format!(
                "pcm: len {} != {}, first difference at {at}",
                self.pcm.len(),
                other.pcm.len()
            );
        }
        match (&self.after_seek, &other.after_seek) {
            (Some(a), Some(b)) => {
                if a.0 != b.0 {
                    return format!("after-seek result: {:?} != {:?}", a.0, b.0);
                }
                if a.1 != b.1 {
                    return format!(
                        "after-seek pcm: len {} != {}, tell {} != {}",
                        a.1.len(),
                        b.1.len(),
                        a.2,
                        b.2
                    );
                }
                if a.2 != b.2 {
                    return format!("after-seek tell: {} != {}", a.2, b.2);
                }
            }
            (a, b) if a.is_some() != b.is_some() => {
                return "after-seek: one run has none".to_string();
            }
            _ => {}
        }
        "runs differ somewhere unlisted".to_string()
    }
}

/// One stream under test, with its window, source and the PCM it produced.
struct Runner<'a> {
    stream: Box<Stream>,
    win: Vec<u8>,
    src: Src<'a>,
    buf: Vec<i16>,
    /// Read calls made against the current source (the `no end` bound counts these).
    reads: u64,
    limit: u64,
    pcm_all: Vec<i16>,
    /// PCM of the reads after the last seek, while `seg_on`.
    segment: Vec<i16>,
    seg_on: bool,
}

impl<'a> Runner<'a> {
    fn new(src: Src<'a>, window: usize, limit: u64) -> Self {
        Runner {
            stream: Box::new(Stream::default()),
            win: vec![0u8; window],
            src,
            buf: Vec::new(),
            reads: 0,
            limit,
            pcm_all: Vec::new(),
            segment: Vec::new(),
            seg_on: false,
        }
    }

    /// The work invariant after the call `call`, with the window the stream was opened with.
    fn work(&self, call: &str) -> Result<(), String> {
        self.stream
            .work()
            .check(self.win.len())
            .map_err(|e| format!("{call}: work check failed ({e}): {:?}", self.stream.work()))
    }

    fn open(&mut self) -> Result<Result<(), StreamError>, String> {
        let r = self.stream.open(&mut self.win, &mut self.src);
        self.work("open")?;
        Ok(r)
    }

    fn seek(&mut self, target: u64) -> Result<Result<(), StreamError>, String> {
        let r = self.stream.seek(&mut self.win, &mut self.src, target);
        self.work(&format!("seek {target}"))?;
        Ok(r)
    }

    /// One `read` of at most `capacity` samples per channel; appends its PCM to the run (and to
    /// the after-seek segment while that is being recorded).
    fn read_once(&mut self, capacity: usize) -> Result<Result<usize, StreamError>, String> {
        if self.reads > self.limit {
            return Err(format!("no end: more than {} read calls", self.limit));
        }
        let ch = usize::from(self.stream.channels()).max(1);
        let need = capacity.saturating_mul(ch);
        if self.buf.len() != need {
            self.buf.resize(need, 0);
        }
        let r = self
            .stream
            .read(&mut self.win, &mut self.src, &mut self.buf);
        self.work("read")?;
        self.reads += 1;
        if let Ok(n) = r {
            if n > capacity {
                return Err(format!("read returned {n} samples for capacity {capacity}"));
            }
            let taken = self.buf.get(..n.saturating_mul(ch)).unwrap_or(&[]);
            self.pcm_all.extend_from_slice(taken);
            if self.seg_on {
                self.segment.extend_from_slice(taken);
            }
        }
        Ok(r)
    }

    /// Reads to the end (0) or the first error; returns that last result.
    fn read_to_end(&mut self, capacity: usize) -> Result<Result<usize, StreamError>, String> {
        loop {
            match self.read_once(capacity)? {
                Ok(0) => return Ok(Ok(0)),
                Ok(_) => {}
                Err(e) => return Ok(Err(e)),
            }
        }
    }

    /// Reads after a seek until the segment holds `SEGMENT_SAMPLES` samples per channel
    /// (or the stream ends or errors). Only the seek-independence check uses segments (the
    /// same capacity on both sides): the identity runs read none, because any segment ends
    /// at a capacity-dependent position and the next seek discards the unread remainder
    /// (pre-campaign fuzzing, 2026-12-11).
    fn read_upto(&mut self, capacity: usize, count: usize) -> Result<(), String> {
        if count == 0 {
            return Ok(());
        }
        let ch = usize::from(self.stream.channels()).max(1);
        while self.segment.len() / ch < SEGMENT_SAMPLES {
            match self.read_once(capacity)? {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        Ok(())
    }

    fn snapshot(
        &self,
        open: Result<(), StreamError>,
        end: Result<usize, StreamError>,
        seeks: Vec<Result<(), StreamError>>,
        seek_tell: u64,
        after_seek: Option<(Result<(), StreamError>, Vec<i16>, u64)>,
    ) -> Out {
        Out {
            open,
            channels: self.stream.channels(),
            rate: self.stream.rate(),
            duration: self.stream.duration(),
            exact: self.stream.duration_exact(),
            pcm: self.pcm_all.clone(),
            skipped: self.stream.skipped_frames(),
            end,
            tell: self.stream.tell(),
            seeks,
            seek_tell,
            after_seek,
        }
    }
}

/// Samples per channel read after each seek before the next seek (see `Runner::read_upto`).
const SEGMENT_SAMPLES: usize = 4608;

/// The `no end` bound of plan 4, task 2: `(input bytes + 1) * 1152 / capacity + 64` read calls,
/// plus slack for the seeks' own reads.
fn read_limit(input_len: usize, capacity: usize, nseeks: usize) -> u64 {
    (input_len as u64 + 1)
        .saturating_mul(1152)
        .saturating_div(capacity.max(1) as u64)
        .saturating_add(64)
        .saturating_add(8 * (nseeks as u64 + 1))
}

/// One stream run: open, optionally read to the end first, then each seek followed by
/// `after_seek_reads` reads, then (when `to_end_after`) read to the end. Every call's work
/// counters are checked against `params.window`.
fn run(
    data: &[u8],
    params: &Params,
    seeks: &[u64],
    read_first: bool,
    after_seek_reads: usize,
    to_end_after: bool,
) -> Result<Out, String> {
    let mut r = Runner::new(
        Src::new(data, params.reads, !params.forward),
        params.window,
        read_limit(data.len(), params.capacity, seeks.len()),
    );
    let open = r.open()?;
    let mut end = Ok(0);
    let mut seek_results = Vec::new();
    let mut seek_tell = 0;
    let mut after_seek = None;
    if open.is_ok() {
        if read_first {
            end = r.read_to_end(params.capacity)?;
        }
        for &target in seeks {
            let sr = r.seek(target)?;
            seek_results.push(sr);
            seek_tell = r.stream.tell();
            r.segment.clear();
            r.seg_on = true;
            r.read_upto(params.capacity, after_seek_reads)?;
            r.seg_on = false;
            after_seek = Some((sr, r.segment.clone(), r.stream.tell()));
        }
        if to_end_after {
            end = r.read_to_end(params.capacity)?;
        }
    }
    Ok(r.snapshot(open, end, seek_results, seek_tell, after_seek))
}

/// SPEC 7's frame-API oracle: the frame API over the whole input, advancing by `used`. Every
/// call meets the per-call rules (`used` >= 1 except `Truncated`, never past the remaining
/// input, a full PCM buffer never `SmallBuffer`, sane sample counts) and `Work::check(0)`; a
/// final call with an empty slice is `Truncated` with `used` 0; more than `data.len() + 2`
/// calls is `no end`.
pub fn check_frame(data: &[u8]) -> Result<(), String> {
    let mut dec = Box::new(Decoder::new());
    let mut pcm = vec![0i16; 2 * 1152];
    let mut pos = 0usize;
    let mut calls = 0u64;
    while pos < data.len() {
        calls += 1;
        if calls > data.len() as u64 + 2 {
            return Err(format!("no end: more than {} calls", data.len() + 2));
        }
        let rest = data.get(pos..).unwrap_or(&[]);
        let d = dec.decode_frame(rest, &mut pcm);
        let w = dec.work();
        w.check(0)
            .map_err(|e| format!("decode_frame at {pos}: work check failed ({e}): {w:?}"))?;
        match d.result {
            Err(DecodeError::Truncated) => {
                if d.used > rest.len() {
                    return Err(format!(
                        "Truncated used {} past {} remaining bytes at {pos}",
                        d.used,
                        rest.len()
                    ));
                }
                break;
            }
            Err(DecodeError::Bad) => {
                if d.used == 0 || d.used > rest.len() {
                    return Err(format!(
                        "Bad used {} (remaining {}) at {pos}",
                        d.used,
                        rest.len()
                    ));
                }
                pos += d.used;
            }
            Err(DecodeError::SmallBuffer) => {
                return Err(format!(
                    "SmallBuffer with a full 2304-short buffer at {pos}"
                ));
            }
            Ok((n, info)) => {
                if d.used == 0 || d.used > rest.len() {
                    return Err(format!(
                        "Ok used {} (remaining {}) at {pos}",
                        d.used,
                        rest.len()
                    ));
                }
                if n == 0 || n > 1152 {
                    return Err(format!("Ok({n}) samples per channel at {pos}"));
                }
                if info.channels == 0 || info.channels > 2 {
                    return Err(format!("Ok channels {} at {pos}", info.channels));
                }
                pos += d.used;
            }
        }
    }
    let d = dec.decode_frame(&[], &mut pcm);
    let w = dec.work();
    w.check(0)
        .map_err(|e| format!("decode_frame(empty): work check failed ({e}): {w:?}"))?;
    if d.result != Err(DecodeError::Truncated) || d.used != 0 {
        return Err(format!(
            "empty input: {:?} used {}, want Truncated used 0",
            d.result, d.used
        ));
    }
    Ok(())
}

/// SPEC 7's stream oracle. The first 8 bytes of `data` are settings (`Settings::parse`); the
/// rest is the input. Checks, beyond every call's work invariant and the read bound:
/// - identity: the run the settings select gives the same open result, PCM, `skipped_frames`,
///   duration and `tell` as whole reads at a capacity of 2304 (same window and seekability);
/// - seek independence (seekable sources): the PCM and `tell` after `seek(t)` are the same
///   whether or not the stream read to the end first;
/// - re-open: a stream used for the input's second half, then re-opened on the whole input,
///   gives the fresh stream's output.
pub fn check_stream(data: &[u8]) -> Result<(), String> {
    let (settings, input) = Settings::parse(data);
    let params = settings.params();
    let whole = Params {
        reads: Reads::Whole,
        capacity: 2304,
        ..params
    };
    // No segment reads in the identity runs: any segment (call- or sample-counted) ends at a
    // capacity-dependent position, and the next seek discards the unread remainder, so totals
    // differ by construction (pre-campaign findings, 2026-12-11). Segments are exercised by
    // the seek-independence check below, at one capacity on both sides.
    let primary = run(input, &params, &settings.seeks, false, 0, true)?;
    let reference = run(input, &whole, &settings.seeks, false, 0, true)?;
    if !primary.same_run(&reference) {
        return Err(format!(
            "identity (settings vs whole reads, capacity 2304): {}",
            primary.diff(&reference)
        ));
    }
    if !settings.forward {
        for &target in &settings.seeks {
            let read_first = run(input, &params, &[target], true, 4, false)?;
            let seek_first = run(input, &params, &[target], false, 4, false)?;
            if read_first.after_seek != seek_first.after_seek {
                let (ra, rb) = (&read_first.after_seek, &seek_first.after_seek);
                let what = match (ra, rb) {
                    (Some(a), Some(b)) if a.0 != b.0 => format!("result {:?} != {:?}", a.0, b.0),
                    (Some(a), Some(b)) if a.1 != b.1 => {
                        let at =
                            a.1.iter()
                                .zip(&b.1)
                                .position(|(x, y)| x != y)
                                .unwrap_or_else(|| a.1.len().min(b.1.len()));
                        format!(
                            "pcm len {} != {}, first difference at {at}",
                            a.1.len(),
                            b.1.len()
                        )
                    }
                    (Some(a), Some(b)) => format!("tell {} != {}", a.2, b.2),
                    _ => "one run has no after-seek reads".to_string(),
                };
                return Err(format!("seek {target} independence: after-seek {what}"));
            }
        }
    }
    // Re-open: the same Stream instance, used for the second half first, then opened on the
    // whole input through a fresh seekable source (the caller rewinds by supplying one).
    let seekable = Params {
        forward: false,
        ..params
    };
    let fresh = run(input, &seekable, &[], false, 0, true)?;
    let other = input.get(input.len() / 2..).unwrap_or(&[]);
    let mut r = Runner::new(
        Src::new(other, seekable.reads, true),
        seekable.window,
        read_limit(other.len(), seekable.capacity, 0),
    );
    if r.open()?.is_ok() {
        let _ = r.read_to_end(seekable.capacity)?;
    }
    r.src = Src::new(input, seekable.reads, true);
    r.reads = 0;
    r.limit = read_limit(input.len(), seekable.capacity, 0);
    r.pcm_all.clear();
    r.segment.clear();
    let open = r.open()?;
    let mut end = Ok(0);
    if open.is_ok() {
        end = r.read_to_end(seekable.capacity)?;
    }
    let reopened = r.snapshot(open, end, Vec::new(), 0, None);
    if !fresh.same_run(&reopened) {
        return Err(format!(
            "re-open after other input: {}",
            fresh.diff(&reopened)
        ));
    }
    Ok(())
}
