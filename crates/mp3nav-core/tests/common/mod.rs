#![allow(dead_code)]
use std::path::PathBuf;

pub mod junk;
pub mod l12gen;

pub fn fixtures() -> PathBuf {
    match std::env::var_os("MP3NAV_FIXTURES") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../libmad-arm1176-starter/tests/fixtures"),
    }
}

/// Layer III valid fixtures: valid/m1_*, m2_*, m25_* (not ff_*, not l2_*), sorted.
pub fn layer3_valid() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(fixtures().join("valid"))
        .expect("fixtures/valid readable")
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.ends_with(".mp3")
                && (n.starts_with("m1_") || n.starts_with("m2_") || n.starts_with("m25_"))
        })
        .collect();
    v.sort();
    v
}

/// Layer II valid fixtures: valid/l2_*.mp3, sorted.
pub fn layer2_valid() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(fixtures().join("valid"))
        .expect("fixtures/valid readable")
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            n.starts_with("l2_") && n.ends_with(".mp3")
        })
        .collect();
    v.sort();
    v
}

/// The text after `"key":` in `obj`, one flat fixture object of an MP3Nav fixture manifest: up to
/// the next `,` or `}`, or through the `]` of an array.
pub fn manifest_field<'a>(obj: &'a str, key: &str) -> &'a str {
    let tag = format!("\"{key}\":");
    let at = obj
        .find(&tag)
        .unwrap_or_else(|| panic!("manifest: no {key} in {obj}"))
        + tag.len();
    let rest = obj[at..].trim_start();
    let end = match rest.starts_with('[') {
        true => rest.find(']').unwrap() + 1,
        false => rest.find([',', '}']).unwrap_or(rest.len()),
    };
    rest[..end].trim()
}

pub fn read(p: impl AsRef<std::path::Path>) -> Vec<u8> {
    std::fs::read(p).expect("readable file")
}

/// Header walk: (offset, header) of each whole frame, from the first sync on, each next frame
/// searched for at the end of the previous one.
pub fn frame_offsets(data: &[u8]) -> Vec<(usize, mp3nav_core::header::Header)> {
    let mut v = Vec::new();
    let mut pos = 0;
    while let Some((off, h)) = mp3nav_core::header::find_frame(&data[pos..]) {
        let at = pos + off;
        if at + h.frame_len > data.len() {
            break;
        }
        v.push((at, h));
        pos = at + h.frame_len;
    }
    v
}

pub type FrameResult =
    Result<(usize, mp3nav_core::decoder::FrameInfo), mp3nav_core::decoder::DecodeError>;

/// One stream decoded call by call, advancing by `used`, until `Truncated` or the end.
pub struct Run {
    /// Interleaved PCM of the `Ok` frames.
    pub pcm: Vec<i16>,
    /// (input offset of the call, result) of every call before `Truncated`.
    pub frames: Vec<(usize, FrameResult)>,
    /// Calls made, the last `Truncated` one included.
    pub calls: usize,
}

pub fn decode_run(dec: &mut mp3nav_core::decoder::Decoder, data: &[u8]) -> Run {
    use mp3nav_core::decoder::DecodeError;
    let mut run = Run {
        pcm: Vec::new(),
        frames: Vec::new(),
        calls: 0,
    };
    let mut pcm = [0i16; 2 * 1152];
    let mut pos = 0;
    while pos < data.len() {
        let d = dec.decode_frame(&data[pos..], &mut pcm);
        run.calls += 1;
        assert!(run.calls <= data.len() + 16, "no progress at {pos}");
        if d.result == Err(DecodeError::Truncated) {
            assert!(d.used <= data.len() - pos);
            break;
        }
        assert!(
            d.used >= 1 && d.used <= data.len() - pos,
            "used {} at {pos}",
            d.used
        );
        if let Ok((n, info)) = d.result {
            run.pcm
                .extend_from_slice(&pcm[..n * info.channels as usize]);
        }
        run.frames.push((pos, d.result));
        pos += d.used;
    }
    run
}

/// MSB-first bit writer for building synthetic bitstreams.
#[derive(Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    nbits: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn put(&mut self, value: u32, nbits: u32) {
        for i in (0..nbits).rev() {
            if self.nbits % 8 == 0 {
                self.bytes.push(0);
            }
            let bit = ((value >> i) & 1) as u8;
            *self.bytes.last_mut().unwrap() |= bit << (7 - self.nbits % 8);
            self.nbits += 1;
        }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

use mp3nav_core::stream::source::Source;

/// A boxed source (the orphan rule forbids `impl Source for Box<dyn Source>` here).
pub struct Dyn<'a>(pub Box<dyn Source + 'a>);

impl Source for Dyn<'_> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        self.0.read(buf)
    }
    fn len(&self) -> Option<u64> {
        self.0.len()
    }
    fn seek(&mut self, pos: u64) -> bool {
        self.0.seek(pos)
    }
}

/// Wraps a source that reports `buf.len() + 100` bytes read after writing `buf.len()` (a
/// misbehaving callback); the stream must clamp it.
pub struct Overreport<S>(pub S);

impl<S: Source> Source for Overreport<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let n = self.0.read(buf);
        if n == buf.len() { n + 100 } else { n }
    }
    fn len(&self) -> Option<u64> {
        self.0.len()
    }
    fn seek(&mut self, pos: u64) -> bool {
        self.0.seek(pos)
    }
}

/// Wraps a source and delivers 1 byte per read.
pub struct OneByte<S>(pub S);

impl<S: Source> Source for OneByte<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let n = buf.len().min(1);
        self.0.read(&mut buf[..n])
    }
    fn len(&self) -> Option<u64> {
        self.0.len()
    }
    fn seek(&mut self, pos: u64) -> bool {
        self.0.seek(pos)
    }
}

/// Wraps a source and delivers ragged read sizes, cycling 1, 7, 3, 4096, 2.
pub struct Ragged<S> {
    pub inner: S,
    step: usize,
}

impl<S> Ragged<S> {
    pub fn new(inner: S) -> Self {
        Ragged { inner, step: 0 }
    }
}

impl<S: Source> Source for Ragged<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        const SIZES: [usize; 5] = [1, 7, 3, 4096, 2];
        let n = buf.len().min(SIZES[self.step % SIZES.len()]);
        self.step += 1;
        self.inner.read(&mut buf[..n])
    }
    fn len(&self) -> Option<u64> {
        self.inner.len()
    }
    fn seek(&mut self, pos: u64) -> bool {
        self.inner.seek(pos)
    }
}

/// Wraps a source as forward-only: no length, no seek.
pub struct ForwardOnly<S>(pub S);

impl<S: Source> Source for ForwardOnly<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        self.0.read(buf)
    }
    fn len(&self) -> Option<u64> {
        None
    }
    fn seek(&mut self, _pos: u64) -> bool {
        false
    }
}

/// Wraps a source whose `seek` always fails (length still known).
pub struct FailingSeek<S>(pub S);

impl<S: Source> Source for FailingSeek<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        self.0.read(buf)
    }
    fn len(&self) -> Option<u64> {
        self.0.len()
    }
    fn seek(&mut self, _pos: u64) -> bool {
        false
    }
}

use mp3nav_core::stream::source::MemorySource;
use mp3nav_core::stream::{Stream, StreamError};

/// A seekable source that accepts seeks past the end (reads there give 0 bytes).
pub struct SeekPastEnd<'a> {
    pub data: &'a [u8],
    pub pos: u64,
}

impl Source for SeekPastEnd<'_> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let rest = usize::try_from(self.pos)
            .ok()
            .and_then(|p| self.data.get(p..))
            .unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        if let (Some(d), Some(s)) = (buf.get_mut(..n), rest.get(..n)) {
            d.copy_from_slice(s);
        }
        self.pos += n as u64;
        n
    }

    fn len(&self) -> Option<u64> {
        Some(self.data.len() as u64)
    }

    fn seek(&mut self, pos: u64) -> bool {
        self.pos = pos;
        true
    }
}

/// How the read callback splits the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reads {
    Whole,
    Over,
    One,
    Ragged,
}

/// Everything a stream run produces.
pub struct Out {
    pub open: Result<(), StreamError>,
    pub channels: u8,
    pub rate: u32,
    pub duration: Option<u64>,
    pub exact: bool,
    /// Interleaved PCM of every `read`.
    pub pcm: Vec<i16>,
    pub skipped: u32,
    /// The result of the last `read` (`Ok(0)` at the end).
    pub end: Result<usize, StreamError>,
    /// `tell()` after the last read.
    pub tell: u64,
    /// `tell()` right after the seek of `stream_seek_all` (0 without one).
    pub seek_tell: u64,
    /// `skipped_frames()` right after that seek, before any post-seek read (0 without one).
    pub seek_skipped: u32,
}

impl Out {
    /// Samples per channel.
    pub fn count(&self) -> usize {
        self.pcm.len() / (self.channels.max(1) as usize)
    }
}

pub fn source<'a>(data: &'a [u8], reads: Reads, forward: bool) -> Dyn<'a> {
    let base = MemorySource::new(data);
    let s: Box<dyn Source + 'a> = match reads {
        Reads::Whole => Box::new(base),
        Reads::Over => Box::new(Overreport(base)),
        Reads::One => Box::new(OneByte(base)),
        Reads::Ragged => Box::new(Ragged::new(base)),
    };
    Dyn(if forward {
        Box::new(ForwardOnly(Dyn(s)))
    } else {
        s
    })
}

/// Opens a stream over `data` and reads it to the end with `capacity` samples per channel per call.
pub fn stream_all(data: &[u8], window: usize, reads: Reads, forward: bool, capacity: usize) -> Out {
    stream_seek_all(data, window, reads, forward, capacity, None).0
}

/// `stream_all`, seeking to `seek` after open when given; also returns the seek's result.
pub fn stream_seek_all(
    data: &[u8],
    window: usize,
    reads: Reads,
    forward: bool,
    capacity: usize,
    seek: Option<u64>,
) -> (Out, Result<(), StreamError>) {
    let mut win = vec![0u8; window];
    let mut src = source(data, reads, forward);
    let mut s = Box::new(Stream::default());
    let open = s.open(&mut win, &mut src);
    let mut out = Out {
        open,
        channels: s.channels(),
        rate: s.rate(),
        duration: s.duration(),
        exact: s.duration_exact(),
        pcm: Vec::new(),
        skipped: 0,
        end: Ok(0),
        tell: 0,
        seek_tell: 0,
        seek_skipped: 0,
    };
    let mut seeked = Ok(());
    if open.is_ok() {
        if let Some(t) = seek {
            seeked = s.seek(&mut win, &mut src, t);
            out.seek_tell = s.tell();
            out.seek_skipped = s.skipped_frames();
        }
        let mut buf = vec![0i16; capacity * s.channels() as usize];
        for _ in 0..(data.len() + 16) * 1152 {
            out.end = s.read(&mut win, &mut src, &mut buf);
            match out.end {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    assert!(
                        n <= capacity && n <= 1152,
                        "read returned {n} for capacity {capacity}"
                    );
                    out.pcm.extend_from_slice(&buf[..n * s.channels() as usize]);
                }
            }
        }
        out.skipped = s.skipped_frames();
        out.tell = s.tell();
    }
    (out, seeked)
}

/// The fixture files of the stream checks: `valid/*.mp3` except `ff_*`, `container/*.mp3` and
/// `stream/*.mp3`, each as (name like `valid/m1_x.mp3`, path), sorted.
pub fn stream_fixtures() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    for dir in ["valid", "container", "stream"] {
        let mut names: Vec<_> = std::fs::read_dir(fixtures().join(dir))
            .unwrap_or_else(|e| panic!("fixtures/{dir} readable: {e}"))
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let n = p.file_name().unwrap().to_string_lossy();
                n.ends_with(".mp3") && !n.starts_with("ff_")
            })
            .collect();
        names.sort();
        for p in names {
            v.push((
                format!("{dir}/{}", p.file_name().unwrap().to_string_lossy()),
                p,
            ));
        }
    }
    v
}

/// Wraps a source whose `seek` works until the shared switch is set, then always fails (a
/// source that breaks after open).
pub struct SeekSwitch<S> {
    pub inner: S,
    pub broken: std::rc::Rc<std::cell::Cell<bool>>,
}

impl<S: Source> Source for SeekSwitch<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        self.inner.read(buf)
    }
    fn len(&self) -> Option<u64> {
        self.inner.len()
    }
    fn seek(&mut self, pos: u64) -> bool {
        !self.broken.get() && self.inner.seek(pos)
    }
}

/// Wraps a source and counts the bytes it delivers.
pub struct Counting<S> {
    pub inner: S,
    pub bytes: std::rc::Rc<std::cell::Cell<u64>>,
}

impl<S: Source> Source for Counting<S> {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        let n = self.inner.read(buf);
        self.bytes.set(self.bytes.get() + n as u64);
        n
    }
    fn len(&self) -> Option<u64> {
        self.inner.len()
    }
    fn seek(&mut self, pos: u64) -> bool {
        self.inner.seek(pos)
    }
}
