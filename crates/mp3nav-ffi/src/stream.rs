//! The stream C API (SPEC 6.1): MP3Nav's `mp3nav_open` family over `mp3nav_core::stream::Stream`,
//! declared in `include/mp3nav_rs.h` and `include/mp3nav_rs_onstack.h`.
//!
//! A stream lives wholly in caller memory: `StreamMem` (the `Stream`, the source state and the
//! window length), then the input window. All-zero memory is a closed stream, so no `Stream` is
//! ever built by value (it is 27 KB; SPEC T7 allows 2 KB of stack). The source adapter is the
//! `SrcState` kept in `mem`, which holds only pointers and numbers.
use core::ffi::{c_int, c_long, c_longlong, c_short, c_ulong, c_void};
use core::{ptr, slice};

use mp3nav_core::deemphasis::DeemphasisMode;
use mp3nav_core::stream::source::Source;
use mp3nav_core::stream::{SeekEntry, Stream, StreamError};

/// `mp3nav_seek_entry` of the C header: `(offset, frame)` checkpoint for VBR indexing.
#[allow(non_camel_case_types)]
pub type mp3nav_seek_entry = SeekEntry;

pub const MP3NAV_MAX_FRAME: c_int = 1152;
pub const MP3NAV_MIN_WINDOW: usize = Stream::MIN_WINDOW;
pub const MP3NAV_DEFAULT_WINDOW: usize = 8192;
pub const MP3NAV_ONSTACK_WORDS: c_ulong = 1024;

pub const MP3NAV_OK: c_int = 0;
pub const MP3NAV_ERR_FORMAT: c_int = -1;
pub const MP3NAV_ERR_UNSUP: c_int = -2;
pub const MP3NAV_ERR_DECODE: c_int = -3;
pub const MP3NAV_ERR_ARG: c_int = -4;

const SEEK_SET: c_int = 0;
const SEEK_END: c_int = 2;

type ReadFn = unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void) -> usize;
type SeekFn = unsafe extern "C" fn(*mut c_void, c_longlong, c_int) -> c_int;
type CloseFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type TellFn = unsafe extern "C" fn(*mut c_void) -> c_long;

/// A job `mp3nav_run_on_stack_fn` runs on its stack.
pub type JobFn = unsafe extern "C" fn(*mut c_void);
/// `mp3nav_run_on_stack_fn`: runs `fn(arg)` with sp at `(stack_base + 4 * stack_words) & ~7`.
pub type RosFn = unsafe extern "C" fn(JobFn, *mut c_void, *mut c_void, c_ulong);

/// `mp3nav_callbacks` of the C header. `close` is never called.
#[repr(C)]
#[allow(non_camel_case_types)]
#[derive(Clone, Copy)]
pub struct mp3nav_callbacks {
    pub read: Option<ReadFn>,
    pub seek: Option<SeekFn>,
    pub close: Option<CloseFn>,
    pub tell: Option<TellFn>,
}

/// Where the stream's bytes come from: the callbacks, or a block of memory. Zero = no source.
#[repr(C)]
struct SrcState {
    ds: *mut c_void,
    read: Option<ReadFn>,
    seek: Option<SeekFn>,
    tell: Option<TellFn>,
    mem: *const u8,
    mem_len: usize,
    mem_pos: usize,
    /// What `tell` gave at open: every offset is relative to it.
    base: i64,
    /// Length from `base`, when `has_len`.
    len: u64,
    has_len: bool,
    is_mem: bool,
}

/// The memory of a stream (`mp3nav_stream` of the C header), then the window.
#[repr(C)]
pub struct StreamMem {
    stream: Stream,
    src: SrcState,
    window_len: u32,
}

#[allow(non_camel_case_types)]
pub type mp3nav_stream = StreamMem;

/// The fixed part of a stream's memory; the window follows it.
const FIXED: usize = size_of::<StreamMem>().next_multiple_of(8);
const _: () = assert!(align_of::<StreamMem>() <= 8);
const _: () = assert!(FIXED <= 30_112);

impl Source for SrcState {
    fn read(&mut self, buf: &mut [u8]) -> usize {
        if buf.is_empty() {
            return 0;
        }
        if self.is_mem {
            let n = self.mem_len.saturating_sub(self.mem_pos).min(buf.len());
            if n > 0 {
                // SAFETY: `mem` points to `mem_len` readable bytes (open's contract), mem_pos + n
                // <= mem_len, and `buf` is the window, which the data does not overlap.
                unsafe {
                    ptr::copy_nonoverlapping(self.mem.add(self.mem_pos), buf.as_mut_ptr(), n)
                };
                self.mem_pos += n;
            }
            return n;
        }
        match self.read {
            // SAFETY: `buf` has room for `buf.len()` bytes; the callback is the caller's.
            Some(f) => unsafe { f(buf.as_mut_ptr().cast(), 1, buf.len(), self.ds) }.min(buf.len()),
            None => 0,
        }
    }

    fn len(&self) -> Option<u64> {
        self.has_len.then_some(self.len)
    }

    fn seek(&mut self, pos: u64) -> bool {
        if self.is_mem {
            return match usize::try_from(pos) {
                Ok(p) if p <= self.mem_len => {
                    self.mem_pos = p;
                    true
                }
                _ => false,
            };
        }
        let (true, Some(f)) = (self.has_len, self.seek) else {
            return false;
        };
        let Some(off) = i64::try_from(pos)
            .ok()
            .and_then(|p| self.base.checked_add(p))
        else {
            return false;
        };
        // SAFETY: the callback is the caller's.
        unsafe { f(self.ds, off, SEEK_SET) == 0 }
    }
}

impl SrcState {
    /// Measures a callback source (SPEC 6.1, Source) and puts it back. `Err` = it could not be
    /// put back after it was moved.
    #[optimize(size)]
    fn probe(&mut self) -> Result<(), ()> {
        let (Some(seek), Some(tell)) = (self.seek, self.tell) else {
            return Ok(());
        };
        // SAFETY: the callbacks are the caller's.
        let base = unsafe { tell(self.ds) };
        if base < 0 {
            return Ok(());
        }
        self.base = i64::from(base);
        // SAFETY: as above.
        let at_end = unsafe { seek(self.ds, 0, SEEK_END) } == 0;
        // SAFETY: as above.
        let end = if at_end { unsafe { tell(self.ds) } } else { -1 };
        // SAFETY: as above.
        let back = unsafe { seek(self.ds, self.base, SEEK_SET) } == 0;
        match (at_end, back) {
            // Moved to the end and cannot return: the source is lost.
            (true, false) => Err(()),
            // Seek to the end failed: a forward-only source, whether or not it moved.
            (false, _) => Ok(()),
            (true, true) => {
                if end >= base {
                    (self.len, self.has_len) = ((i64::from(end) - self.base) as u64, true);
                }
                Ok(())
            }
        }
    }
}

fn code(e: StreamError) -> c_int {
    match e {
        StreamError::Format => MP3NAV_ERR_FORMAT,
        StreamError::Unsupported => MP3NAV_ERR_UNSUP,
        StreamError::Decode => MP3NAV_ERR_DECODE,
        StreamError::Arg => MP3NAV_ERR_ARG,
    }
}

/// The stream, its source and its window, as three disjoint borrows.
///
/// # Safety
/// `m` is non-null, aligned and points to stream memory from `open` (or all-zero memory), at
/// least `FIXED + window_len` bytes, and nothing else uses it for `'a`.
unsafe fn parts<'a>(m: *mut StreamMem) -> (&'a mut Stream, &'a mut SrcState, &'a mut [u8]) {
    // SAFETY: the fields and the window are disjoint parts of the memory (caller contract);
    // `window_len` was set by open from the memory size (or is 0).
    unsafe {
        let len = (*m).window_len as usize;
        (
            &mut *ptr::addr_of_mut!((*m).stream),
            &mut *ptr::addr_of_mut!((*m).src),
            slice::from_raw_parts_mut(m.cast::<u8>().add(FIXED), len),
        )
    }
}

/// `*s` when `s` is non-null and aligned.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
unsafe fn stream_ref<'a>(s: *const StreamMem) -> Option<&'a Stream> {
    if !s.is_aligned() {
        return None;
    }
    // SAFETY: non-null and aligned, a stream (caller contract).
    unsafe { s.as_ref() }.map(|m| &m.stream)
}

/// Bytes of memory for a stream with a `window`-byte input window: the fixed part plus
/// `max(window, MIN_WINDOW)` rounded up to 8. A window too big for `size_t` saturates, so that the
/// caller's allocation fails rather than wraps.
#[unsafe(no_mangle)]
#[optimize(size)]
pub extern "C" fn mp3nav_memsize(window: usize) -> usize {
    let w = window.max(MP3NAV_MIN_WINDOW);
    w.checked_next_multiple_of(8)
        .and_then(|w| w.checked_add(FIXED))
        .unwrap_or(usize::MAX)
}

/// Checks the arguments common to `open` and `open_memory`, zeroes the stream memory and sets the
/// window length.
///
/// # Safety
/// `out` is null or writable; `mem` is null or points to `memsize` writable bytes.
#[optimize(size)]
unsafe fn prepare(
    out: *mut *mut StreamMem,
    mem: *mut c_void,
    memsize: usize,
) -> Option<*mut StreamMem> {
    if out.is_null()
        || !out.is_aligned()
        || mem.is_null()
        || !mem.addr().is_multiple_of(8)
        || memsize < mp3nav_memsize(MP3NAV_MIN_WINDOW)
    {
        return None;
    }
    let m = mem.cast::<StreamMem>();
    // SAFETY: `mem` holds memsize >= FIXED + 4096 writable bytes, 8-aligned (>= the alignment
    // of StreamMem), and all-zero bytes are a closed stream and no source.
    unsafe {
        ptr::write_bytes(m, 0, 1);
        (*m).window_len = u32::try_from(memsize - FIXED).unwrap_or(u32::MAX);
    }
    Some(m)
}

/// Opens the stream in `m` over its source state; writes `*out` on success.
///
/// # Safety
/// `m` came from `prepare` and its source state is set; `out` is writable.
#[optimize(size)]
unsafe fn finish(out: *mut *mut StreamMem, m: *mut StreamMem) -> c_int {
    // SAFETY: `m` is prepared memory (caller contract).
    let (stream, src, win) = unsafe { parts(m) };
    match stream.open(win, src) {
        Ok(()) => {
            // SAFETY: `out` is non-null, aligned and writable (checked by `prepare`).
            unsafe { *out = m };
            MP3NAV_OK
        }
        Err(e) => code(e),
    }
}

/// Opens a stream over callbacks (SPEC 6.1). `*out` is written only on `MP3NAV_OK`.
///
/// # Safety
/// `out` is null or writable; `mem` is null or points to `memsize` writable bytes that nothing
/// else uses while the stream is open; `cb` is null or points to a `mp3nav_callbacks` that
/// outlives nothing but this call, and its functions work on `datasource` until the stream is
/// closed.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_open(
    out: *mut *mut mp3nav_stream,
    mem: *mut c_void,
    memsize: usize,
    datasource: *mut c_void,
    cb: *const mp3nav_callbacks,
) -> c_int {
    if cb.is_null() || !cb.is_aligned() {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: non-null and aligned, a mp3nav_callbacks (caller contract).
    let cb = unsafe { *cb };
    // Every argument error leaves `mem` untouched, so `read` is checked before `prepare` zeroes it.
    if cb.read.is_none() {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: `out` and `mem` are as `prepare` needs (caller contract).
    let Some(m) = (unsafe { prepare(out, mem, memsize) }) else {
        return MP3NAV_ERR_ARG;
    };
    // SAFETY: `m` is prepared memory.
    let (_, src, _) = unsafe { parts(m) };
    (src.ds, src.read, src.seek, src.tell) = (datasource, cb.read, cb.seek, cb.tell);
    if src.probe().is_err() {
        return MP3NAV_ERR_DECODE;
    }
    // SAFETY: `m` is prepared with its source set; `out` was checked.
    unsafe { finish(out, m) }
}

/// Opens a stream over `len` bytes at `data`, which must stay readable while the stream is open.
///
/// # Safety
/// As `mp3nav_open`; `data` is null or points to `len` readable bytes.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_open_memory(
    out: *mut *mut mp3nav_stream,
    mem: *mut c_void,
    memsize: usize,
    data: *const c_void,
    len: usize,
) -> c_int {
    if data.is_null() && len > 0 {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: `out` and `mem` are as `prepare` needs (caller contract).
    let Some(m) = (unsafe { prepare(out, mem, memsize) }) else {
        return MP3NAV_ERR_ARG;
    };
    // SAFETY: `m` is prepared memory.
    let (_, src, _) = unsafe { parts(m) };
    (src.mem, src.mem_len, src.is_mem) = (data.cast(), len, true);
    (src.len, src.has_len) = (len as u64, true);
    // SAFETY: `m` is prepared with its source set; `out` was checked.
    unsafe { finish(out, m) }
}

/// Reads at most one frame: up to `capacity` samples per channel, interleaved, into `pcm`.
/// Returns samples per channel, 0 at the end, or a negative result.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`; `pcm` is null or points to `capacity` x channels
/// writable shorts (or 1,152 x channels, if that is fewer).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_read(
    s: *mut mp3nav_stream,
    pcm: *mut c_short,
    capacity: c_int,
) -> c_int {
    if s.is_null() || !s.is_aligned() || pcm.is_null() || !pcm.is_aligned() || capacity < 1 {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: a non-null, aligned stream (caller contract).
    let (stream, src, win) = unsafe { parts(s) };
    // A frame holds at most 1,152 samples per channel, so a bigger capacity changes nothing. The
    // channel count is 0 before a successful open: an empty slice, never one of unknown length.
    let samples =
        (capacity.min(MP3NAV_MAX_FRAME) as usize).checked_mul(usize::from(stream.channels()));
    let Some(samples) = samples else {
        return MP3NAV_ERR_ARG;
    };
    // SAFETY: `pcm` is non-null and aligned, and holds `samples` shorts (caller contract).
    let pcm = unsafe { slice::from_raw_parts_mut(pcm, samples) };
    match stream.read(win, src, pcm) {
        Ok(n) => n as c_int,
        Err(e) => code(e),
    }
}

/// Channels of the stream, 0 for a null or closed one.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_channels(s: *const mp3nav_stream) -> c_int {
    // SAFETY: caller contract.
    unsafe { stream_ref(s) }.map_or(0, |s| c_int::from(s.channels()))
}

/// Sample rate in Hz, 0 for a null or closed stream.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_rate(s: *const mp3nav_stream) -> c_long {
    // SAFETY: caller contract.
    unsafe { stream_ref(s) }.map_or(0, |s| s.rate() as c_long)
}

/// Length in samples per channel, -1 if unknown (or for a null stream).
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_duration(s: *const mp3nav_stream) -> c_longlong {
    // SAFETY: caller contract.
    unsafe { stream_ref(s) }
        .and_then(Stream::duration)
        .map_or(-1, |d| c_longlong::try_from(d).unwrap_or(c_longlong::MAX))
}

/// 1 when the duration comes from the Xing/Info tag's frame count.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_duration_exact(s: *const mp3nav_stream) -> c_int {
    // SAFETY: caller contract.
    unsafe { stream_ref(s) }.map_or(0, |s| c_int::from(s.duration_exact()))
}

/// Moves to output position `sample`, clamped to [0, duration] (a negative one is 0).
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_seek(s: *mut mp3nav_stream, sample: c_longlong) -> c_int {
    if s.is_null() || !s.is_aligned() {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: a non-null, aligned stream (caller contract).
    let (stream, src, win) = unsafe { parts(s) };
    match stream.seek(win, src, u64::try_from(sample).unwrap_or(0)) {
        Ok(()) => MP3NAV_OK,
        Err(e) => code(e),
    }
}

/// The output position of the next sample `mp3nav_read` returns.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_tell(s: *const mp3nav_stream) -> c_longlong {
    // SAFETY: caller contract.
    unsafe { stream_ref(s) }.map_or(0, |s| {
        c_longlong::try_from(s.tell()).unwrap_or(c_longlong::MAX)
    })
}

/// Frames dropped as damaged, incompatible or cut off.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_skipped_frames(s: *const mp3nav_stream) -> c_ulong {
    // SAFETY: caller contract.
    unsafe { stream_ref(s) }.map_or(0, |s| c_ulong::from(s.skipped_frames()))
}

/// Enables (non-zero) or disables (`0`, default) optional packet-loss concealment on dropped,
/// incompatible, or truncated frames. Returns `MP3NAV_OK` or `MP3NAV_ERR_ARG`.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_set_plc(s: *mut mp3nav_stream, enable: c_int) -> c_int {
    if s.is_null() || !s.is_aligned() {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: a non-null, aligned stream (caller contract).
    let (stream, _, _) = unsafe { parts(s) };
    stream.set_plc(enable != 0);
    MP3NAV_OK
}

/// Sets the de-emphasis filter mode (`MP3NAV_DEEMPH_*`). Returns `MP3NAV_OK` or `MP3NAV_ERR_ARG`.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_set_deemphasis(s: *mut mp3nav_stream, mode: c_int) -> c_int {
    if s.is_null() || !s.is_aligned() {
        return MP3NAV_ERR_ARG;
    }
    let Some(mode) = u8::try_from(mode).ok().and_then(DeemphasisMode::from_u8) else {
        return MP3NAV_ERR_ARG;
    };
    // SAFETY: a non-null, aligned stream (caller contract).
    let (stream, _, _) = unsafe { parts(s) };
    stream.set_deemphasis(mode);
    MP3NAV_OK
}

/// Scans frame headers into `entries[0..max_entries]` (zero allocation), upgrades `mp3nav_duration`
/// to exact, restores the stream position, and returns the number of entries written (`>= 0`) or a
/// negative `mp3nav_result`.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`; `entries` is null or points to `max_entries`
/// writable `mp3nav_seek_entry` structs that do not overlap `s`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_build_index(
    s: *mut mp3nav_stream,
    entries: *mut mp3nav_seek_entry,
    max_entries: usize,
) -> c_int {
    if s.is_null()
        || !s.is_aligned()
        || entries.is_null()
        || !entries.is_aligned()
        || max_entries == 0
        || max_entries > isize::MAX as usize / size_of::<mp3nav_seek_entry>()
    {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: non-null, aligned stream (caller contract).
    let (stream, src, win) = unsafe { parts(s) };
    // SAFETY: non-null, aligned, non-overlapping slice of `max_entries` entries (caller contract).
    let buf = unsafe { slice::from_raw_parts_mut(entries, max_entries) };
    match stream.build_index(win, src, buf) {
        Ok(n) => c_int::try_from(n).unwrap_or(c_int::MAX),
        Err(e) => code(e),
    }
}

/// Sample-exact seek using an index built by `mp3nav_build_index`. Falls back to `mp3nav_seek`
/// when `count == 0` (`entries` may be null when `count == 0`).
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`; `entries` points to `count` readable
/// `mp3nav_seek_entry` structs (or is null when `count == 0`).
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_seek_indexed(
    s: *mut mp3nav_stream,
    entries: *const mp3nav_seek_entry,
    count: usize,
    sample: c_longlong,
) -> c_int {
    if s.is_null() || !s.is_aligned() {
        return MP3NAV_ERR_ARG;
    }
    if count > 0
        && (entries.is_null()
            || !entries.is_aligned()
            || count > isize::MAX as usize / size_of::<mp3nav_seek_entry>())
    {
        return MP3NAV_ERR_ARG;
    }
    // SAFETY: non-null, aligned stream (caller contract).
    let (stream, src, win) = unsafe { parts(s) };
    let idx: &[SeekEntry] = if count == 0 {
        &[]
    } else {
        // SAFETY: non-null, aligned, valid slice of `count` entries (caller contract).
        unsafe { slice::from_raw_parts(entries, count) }
    };
    match stream.seek_indexed(win, src, idx, u64::try_from(sample).unwrap_or(0)) {
        Ok(()) => MP3NAV_OK,
        Err(e) => code(e),
    }
}

/// Closes the stream: later calls on its memory see a closed stream. The memory is the caller's
/// to free; the source is not closed. A null `s` is ignored.
///
/// # Safety
/// `s` is null or a stream from `mp3nav_open*`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_close(s: *mut mp3nav_stream) {
    if s.is_null() || !s.is_aligned() {
        return;
    }
    // SAFETY: a non-null, aligned stream, whose all-zero state is a closed stream.
    unsafe { ptr::write_bytes(ptr::addr_of_mut!((*s).stream), 0, 1) };
}

/// The arguments of `mp3nav_open`, and its result.
#[repr(C)]
struct OpenJob {
    out: *mut *mut mp3nav_stream,
    mem: *mut c_void,
    memsize: usize,
    datasource: *mut c_void,
    cb: *const mp3nav_callbacks,
    result: c_int,
}

#[optimize(size)]
unsafe extern "C" fn run_open(arg: *mut c_void) {
    // SAFETY: `arg` is the `OpenJob` of `mp3nav_open_onstack`.
    unsafe {
        let j = &mut *arg.cast::<OpenJob>();
        j.result = mp3nav_open(j.out, j.mem, j.memsize, j.datasource, j.cb);
    }
}

/// `mp3nav_open`, run by `ros` on the given stack.
///
/// # Safety
/// As `mp3nav_open`; `ros` is null or a runner that calls the job once on `stack`, which holds
/// `stack_words` words.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_open_onstack(
    ros: Option<RosFn>,
    stack: *mut c_void,
    stack_words: c_ulong,
    out: *mut *mut mp3nav_stream,
    mem: *mut c_void,
    memsize: usize,
    datasource: *mut c_void,
    cb: *const mp3nav_callbacks,
) -> c_int {
    let Some(ros) = ros else {
        return MP3NAV_ERR_ARG;
    };
    let mut job = OpenJob {
        out,
        mem,
        memsize,
        datasource,
        cb,
        result: MP3NAV_ERR_ARG,
    };
    // SAFETY: `run_open` takes an `OpenJob`, which lives through the call.
    unsafe { ros(run_open, ptr::addr_of_mut!(job).cast(), stack, stack_words) };
    job.result
}

/// The arguments of `mp3nav_read`, and its result.
#[repr(C)]
struct ReadJob {
    s: *mut mp3nav_stream,
    pcm: *mut c_short,
    capacity: c_int,
    result: c_int,
}

unsafe extern "C" fn run_read(arg: *mut c_void) {
    // SAFETY: `arg` is the `ReadJob` of `mp3nav_read_onstack`.
    unsafe {
        let j = &mut *arg.cast::<ReadJob>();
        j.result = mp3nav_read(j.s, j.pcm, j.capacity);
    }
}

/// `mp3nav_read`, run by `ros` on the given stack.
///
/// # Safety
/// As `mp3nav_read`; `ros` is null or a runner that calls the job once on `stack`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_read_onstack(
    ros: Option<RosFn>,
    stack: *mut c_void,
    stack_words: c_ulong,
    s: *mut mp3nav_stream,
    pcm: *mut c_short,
    capacity: c_int,
) -> c_int {
    let Some(ros) = ros else {
        return MP3NAV_ERR_ARG;
    };
    let mut job = ReadJob {
        s,
        pcm,
        capacity,
        result: MP3NAV_ERR_ARG,
    };
    // SAFETY: `run_read` takes a `ReadJob`, which lives through the call.
    unsafe { ros(run_read, ptr::addr_of_mut!(job).cast(), stack, stack_words) };
    job.result
}

/// The arguments of `mp3nav_seek`, and its result.
#[repr(C)]
struct SeekJob {
    s: *mut mp3nav_stream,
    sample: c_longlong,
    result: c_int,
}

#[optimize(size)]
unsafe extern "C" fn run_seek(arg: *mut c_void) {
    // SAFETY: `arg` is the `SeekJob` of `mp3nav_seek_onstack`.
    unsafe {
        let j = &mut *arg.cast::<SeekJob>();
        j.result = mp3nav_seek(j.s, j.sample);
    }
}

/// `mp3nav_seek`, run by `ros` on the given stack.
///
/// # Safety
/// As `mp3nav_seek`; `ros` is null or a runner that calls the job once on `stack`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_seek_onstack(
    ros: Option<RosFn>,
    stack: *mut c_void,
    stack_words: c_ulong,
    s: *mut mp3nav_stream,
    sample: c_longlong,
) -> c_int {
    let Some(ros) = ros else {
        return MP3NAV_ERR_ARG;
    };
    let mut job = SeekJob {
        s,
        sample,
        result: MP3NAV_ERR_ARG,
    };
    // SAFETY: `run_seek` takes a `SeekJob`, which lives through the call.
    unsafe { ros(run_seek, ptr::addr_of_mut!(job).cast(), stack, stack_words) };
    job.result
}

#[cfg(test)]
#[allow(clippy::undocumented_unsafe_blocks)] // test calls under the functions' # Safety contracts
mod tests {
    use super::*;
    use core::cell::{Cell, RefCell};
    use mp3nav_core::decoder::Decoder;
    use mp3nav_core::stream::source::MemorySource;
    use std::path::PathBuf;

    const SENTINEL: usize = 0x1234_5678;

    fn fixtures() -> PathBuf {
        match std::env::var_os("MP3NAV_FIXTURES") {
            Some(p) => PathBuf::from(p),
            None => PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../libmad-arm1176-starter/tests/fixtures"),
        }
    }

    /// valid/*.mp3 (not ff_*), container/*.mp3 and stream/*.mp3: (name, bytes), sorted.
    fn all_fixtures() -> Vec<(String, Vec<u8>)> {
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
            let want = match dir {
                "valid" => 16,
                "container" => 8,
                _ => 1,
            };
            assert_eq!(
                names.len(),
                want,
                "fixtures/{dir} holds {} mp3 files",
                names.len()
            );
            for p in names {
                let n = format!("{dir}/{}", p.file_name().unwrap().to_string_lossy());
                v.push((n, std::fs::read(&p).unwrap()));
            }
        }
        assert_eq!(v.len(), 25, "fixture total");
        v
    }

    fn fixture(rel: &str) -> Vec<u8> {
        std::fs::read(fixtures().join(rel)).expect("fixture")
    }

    /// A datasource: a cursor on bytes, with switches to break it.
    struct Cur {
        data: Vec<u8>,
        pos: Cell<usize>,
        /// Most bytes one read delivers.
        chunk: usize,
        /// Every seek fails.
        fail_seek: Cell<bool>,
        /// Seeks with SEEK_END fail.
        fail_end: bool,
        /// Seeks with SEEK_SET fail.
        fail_set: bool,
        /// A read that fills the request reports 7 bytes more than it was asked for.
        over_read: bool,
        /// The first this many `tell` calls work; later ones return -1.
        tell_ok_calls: u32,
        tell_calls: Cell<u32>,
    }

    impl Cur {
        fn new(data: &[u8]) -> Cur {
            Cur {
                data: data.to_vec(),
                pos: Cell::new(0),
                chunk: usize::MAX,
                fail_seek: Cell::new(false),
                fail_end: false,
                fail_set: false,
                over_read: false,
                tell_ok_calls: u32::MAX,
                tell_calls: Cell::new(0),
            }
        }
        /// `prefix` bytes of junk, then `data`, the cursor at the start of `data` (so every
        /// offset the stream uses is relative to that).
        fn with_prefix(prefix: usize, data: &[u8]) -> Cur {
            let mut all = vec![0x55u8; prefix];
            all.extend_from_slice(data);
            let c = Cur::new(&all);
            c.pos.set(prefix);
            c
        }
        fn ds(&self) -> *mut c_void {
            ptr::from_ref(self).cast_mut().cast()
        }
    }

    fn cur<'a>(ds: *mut c_void) -> &'a Cur {
        // SAFETY: every test passes `Cur::ds`, and the Cur outlives the stream.
        unsafe { &*ds.cast::<Cur>() }
    }

    extern "C" fn cb_read(p: *mut c_void, size: usize, nmemb: usize, ds: *mut c_void) -> usize {
        let c = cur(ds);
        let rest = c.data.len().saturating_sub(c.pos.get());
        let n = (size * nmemb).min(c.chunk).min(rest);
        // SAFETY: `p` has room for size * nmemb bytes and n is at most that.
        unsafe { ptr::copy_nonoverlapping(c.data.as_ptr().add(c.pos.get()), p.cast(), n) };
        c.pos.set(c.pos.get() + n);
        if c.over_read && n == size * nmemb {
            n + 7
        } else {
            n
        }
    }

    extern "C" fn cb_seek(ds: *mut c_void, off: i64, whence: c_int) -> c_int {
        let c = cur(ds);
        if c.fail_seek.get() || (whence == 2 && c.fail_end) || (whence == 0 && c.fail_set) {
            return -1;
        }
        let base = match whence {
            0 => 0,
            1 => c.pos.get() as i64,
            _ => c.data.len() as i64,
        };
        match usize::try_from(base + off) {
            // Past the end is legal: a later read returns 0.
            Ok(p) => {
                c.pos.set(p);
                0
            }
            Err(_) => -1,
        }
    }

    extern "C" fn cb_tell(ds: *mut c_void) -> c_long {
        let c = cur(ds);
        c.tell_calls.set(c.tell_calls.get() + 1);
        if c.tell_calls.get() > c.tell_ok_calls {
            return -1;
        }
        c.pos.get() as c_long
    }

    fn seekable() -> mp3nav_callbacks {
        mp3nav_callbacks {
            read: Some(cb_read),
            seek: Some(cb_seek),
            close: None,
            tell: Some(cb_tell),
        }
    }

    fn forward_only() -> mp3nav_callbacks {
        mp3nav_callbacks {
            read: Some(cb_read),
            seek: None,
            close: None,
            tell: None,
        }
    }

    fn memory(window: usize) -> Vec<u64> {
        vec![u64::MAX; mp3nav_memsize(window).div_ceil(8)]
    }

    fn open_cb(mem: &mut [u64], c: &Cur, cb: &mp3nav_callbacks) -> (c_int, *mut mp3nav_stream) {
        let mut s = SENTINEL as *mut mp3nav_stream;
        // SAFETY: `mem` is 8-aligned and big enough; `c` and `cb` outlive the stream.
        let r = unsafe { mp3nav_open(&mut s, mem.as_mut_ptr().cast(), mem.len() * 8, c.ds(), cb) };
        (r, s)
    }

    fn open_mem(mem: &mut [u64], data: &[u8]) -> (c_int, *mut mp3nav_stream) {
        let mut s = SENTINEL as *mut mp3nav_stream;
        // SAFETY: as in `open_cb`; `data` outlives the stream.
        let r = unsafe {
            mp3nav_open_memory(
                &mut s,
                mem.as_mut_ptr().cast(),
                mem.len() * 8,
                data.as_ptr().cast(),
                data.len(),
            )
        };
        (r, s)
    }

    /// Everything `mp3nav_read` returns from here to the end.
    fn c_all(s: *mut mp3nav_stream) -> Vec<i16> {
        // SAFETY: `s` is an open stream, and `buf` holds 1152 samples of every channel.
        let ch = unsafe { mp3nav_channels(s) } as usize;
        let (mut out, mut buf) = (Vec::new(), vec![0i16; 1152 * ch]);
        loop {
            // SAFETY: as above.
            let n = unsafe { mp3nav_read(s, buf.as_mut_ptr(), 1152) };
            assert!(n >= 0, "read gave {n}");
            if n == 0 {
                return out;
            }
            out.extend_from_slice(&buf[..n as usize * ch]);
        }
    }

    /// The core `Stream` over the same bytes, with its window and source.
    struct Core<'a> {
        st: Box<Stream>,
        win: Vec<u8>,
        src: MemorySource<'a>,
    }

    impl<'a> Core<'a> {
        fn open(data: &'a [u8]) -> Core<'a> {
            let mut c = Core {
                st: Box::default(),
                win: vec![0u8; 8192],
                src: MemorySource::new(data),
            };
            c.st.open(&mut c.win, &mut c.src).expect("core open");
            c
        }

        fn all(&mut self) -> Vec<i16> {
            let ch = self.st.channels() as usize;
            let (mut out, mut buf) = (Vec::new(), vec![0i16; 1152 * ch]);
            loop {
                let n = self
                    .st
                    .read(&mut self.win, &mut self.src, &mut buf)
                    .expect("core read");
                if n == 0 {
                    return out;
                }
                out.extend_from_slice(&buf[..n * ch]);
            }
        }
    }

    #[test]
    fn memsize_values() {
        // FIXED <= 30_112 is the const assertion at its definition.
        assert!(FIXED.is_multiple_of(8));
        assert_eq!(mp3nav_memsize(0), FIXED + 4096);
        assert_eq!(mp3nav_memsize(4096), FIXED + 4096);
        assert_eq!(mp3nav_memsize(4097), FIXED + 4104);
        assert_eq!(mp3nav_memsize(8192), FIXED + 8192);
        assert!(mp3nav_memsize(MP3NAV_DEFAULT_WINDOW) <= 38_312);
        // A huge window must not wrap to a small size.
        assert!(mp3nav_memsize(usize::MAX) >= usize::MAX - 8);
        assert!(mp3nav_memsize(usize::MAX - 3) >= usize::MAX - 8);
    }

    #[test]
    fn open_rejects_bad_arguments() {
        let data = fixture("valid/m1_cbr128_stereo_tone.mp3");
        let c = Cur::new(&data);
        let (cb, no_read) = (
            seekable(),
            mp3nav_callbacks {
                read: None,
                ..seekable()
            },
        );
        let mut m = memory(4096);
        let size = m.len() * 8;
        let p = m.as_mut_ptr().cast::<c_void>();
        let sentinel = SENTINEL as *mut mp3nav_stream;
        let mut out = sentinel;
        let po: *mut *mut mp3nav_stream = &mut out;
        // SAFETY: every pointer is null, valid, or deliberately misaligned or too small; the
        // functions must reject those before touching them.
        unsafe {
            let nul: *mut c_void = ptr::null_mut();
            assert_eq!(
                mp3nav_open(ptr::null_mut(), p, size, c.ds(), &cb),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_open(po, nul, size, c.ds(), &cb), MP3NAV_ERR_ARG);
            assert_eq!(
                mp3nav_open(po, p, size, c.ds(), ptr::null()),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_open(po, p, size, c.ds(), &no_read), MP3NAV_ERR_ARG);
            assert_eq!(
                mp3nav_open(po, p.byte_add(4), size - 8, c.ds(), &cb),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_open(po, p, size - 8, c.ds(), &cb), MP3NAV_ERR_ARG);
            let (d, n) = (data.as_ptr().cast::<c_void>(), data.len());
            assert_eq!(
                mp3nav_open_memory(ptr::null_mut(), p, size, d, n),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_open_memory(po, nul, size, d, n), MP3NAV_ERR_ARG);
            assert_eq!(
                mp3nav_open_memory(po, p.byte_add(4), size - 8, d, n),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_open_memory(po, p, size - 8, d, n), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_open_memory(po, p, size, nul, 5), MP3NAV_ERR_ARG);
            // No data at all is not a stream.
            assert_eq!(mp3nav_open_memory(po, p, size, nul, 0), MP3NAV_ERR_FORMAT);
        }
        assert_eq!(out, sentinel, "*out is written only on OK");
        // Junk is not a stream either; *out stays.
        let junk = vec![0x55u8; 20_000];
        let (r, s) = open_mem(&mut m, &junk);
        assert_eq!((r, s), (MP3NAV_ERR_FORMAT, sentinel));
        // A source that cannot be put back after measuring is a failure.
        let mut broken = Cur::new(&data);
        broken.fail_set = true;
        assert_eq!(open_cb(&mut m, &broken, &cb), (MP3NAV_ERR_DECODE, sentinel));
    }

    #[test]
    fn c_api_matches_core() {
        let mut seeks = 0;
        for (name, data) in all_fixtures() {
            let c = Cur::new(&data);
            let cb = seekable();
            for via_memory in [false, true] {
                let mut m = memory(8192);
                let (r, s) = if via_memory {
                    open_mem(&mut m, &data)
                } else {
                    open_cb(&mut m, &c, &cb)
                };
                assert_eq!(r, MP3NAV_OK, "{name} open");
                let mut core = Core::open(&data);
                let what = format!("{name} memory={via_memory}");
                // SAFETY: `s` is the stream just opened.
                unsafe {
                    assert_eq!(
                        mp3nav_channels(s),
                        c_int::from(core.st.channels()),
                        "{what}"
                    );
                    assert_eq!(mp3nav_rate(s), core.st.rate() as c_long, "{what}");
                    assert_eq!(
                        mp3nav_duration(s),
                        core.st.duration().map_or(-1, |d| d as i64),
                        "{what}"
                    );
                    assert_eq!(
                        mp3nav_duration_exact(s),
                        c_int::from(core.st.duration_exact()),
                        "{what}"
                    );
                }
                assert_eq!(c_all(s), core.all(), "{what} pcm");
                // SAFETY: as above.
                unsafe {
                    assert_eq!(
                        mp3nav_skipped_frames(s),
                        core.st.skipped_frames() as c_ulong,
                        "{what}"
                    );
                    assert_eq!(mp3nav_tell(s), core.st.tell() as i64, "{what} tell");
                }
                let Some(half) = core.st.duration().map(|d| d / 2) else {
                    // SAFETY: as above.
                    unsafe { mp3nav_close(s) };
                    continue;
                };
                seeks += 1;
                core.st
                    .seek(&mut core.win, &mut core.src, half)
                    .expect("core seek");
                // SAFETY: as above.
                assert_eq!(
                    unsafe { mp3nav_seek(s, half as i64) },
                    MP3NAV_OK,
                    "{what} seek"
                );
                // SAFETY: as above.
                assert_eq!(
                    unsafe { mp3nav_tell(s) },
                    core.st.tell() as i64,
                    "{what} tell after seek"
                );
                assert_eq!(c_all(s), core.all(), "{what} pcm after seek");
                // SAFETY: as above.
                unsafe { mp3nav_close(s) };
            }
        }
        assert_eq!(
            seeks,
            2 * 25,
            "every fixture has a duration, so every one is seeked"
        );
    }

    /// The reference: what a plain memory source gives for `data`, and its duration.
    fn reference(data: &[u8]) -> (Vec<i16>, c_longlong) {
        let mut m = memory(8192);
        let (r, s) = open_mem(&mut m, data);
        assert_eq!(r, MP3NAV_OK);
        // SAFETY: `s` is open.
        let d = unsafe { mp3nav_duration(s) };
        (c_all(s), d)
    }

    /// Every offset is relative to what `tell` gave at open: junk before it is never seen.
    #[test]
    fn offsets_are_relative_to_the_tell_at_open() {
        // 1,000 bytes of junk, and more than the first-frame search covers (65,536): only a
        // stream that works from the base can open the second.
        for (name, prefix) in [
            ("container/lame_cbr128_stereo.mp3", 1000),
            ("container/lame_vbr2_joint.mp3", 1000),
            ("container/lame_cbr128_stereo.mp3", 70_000),
            ("container/lame_vbr2_joint.mp3", 70_000),
        ] {
            let data = fixture(name);
            let (want, dur) = reference(&data);
            assert!(dur > 0 && !want.is_empty());
            let c = Cur::with_prefix(prefix, &data);
            let mut m = memory(8192);
            let (r, s) = open_cb(&mut m, &c, &seekable());
            assert_eq!(r, MP3NAV_OK, "{name}");
            let mut mr = memory(8192);
            let (_, rs) = open_mem(&mut mr, &data);
            // SAFETY: `s` and `rs` are open streams over the same audio.
            unsafe {
                assert_eq!(mp3nav_duration(s), dur, "{name} duration");
                assert!(c_all(s) == want, "{name} pcm from the base");
                assert_eq!(mp3nav_seek(s, dur / 2), MP3NAV_OK);
                assert_eq!(mp3nav_seek(rs, dur / 2), MP3NAV_OK);
                assert_eq!(mp3nav_tell(s), mp3nav_tell(rs), "{name} tell after seek");
                assert!(c_all(s) == c_all(rs), "{name} pcm after seek");
                assert_eq!(mp3nav_seek(s, 0), MP3NAV_OK);
                assert!(c_all(s) == want, "{name} pcm after seek to 0");
            }
        }
    }

    /// A source that opens as forward-only: its result, its PCM and its seek are those of a
    /// forward-only source, and the position was put back where `tell` said (the PCM starts at
    /// the first byte).
    fn assert_forward_only(c: &Cur, want: &[i16], what: &str) {
        let mut m = memory(8192);
        let (r, s) = open_cb(&mut m, c, &seekable());
        assert_eq!(r, MP3NAV_OK, "{what}");
        // SAFETY: `s` is open.
        unsafe {
            assert_eq!(mp3nav_duration(s), -1, "{what}");
            assert_eq!(mp3nav_seek(s, 100), MP3NAV_ERR_UNSUP, "{what}");
        }
        assert!(c_all(s) == want, "{what} pcm");
    }

    #[test]
    fn callback_edge_cases() {
        let data = fixture("container/lame_t_cbr160.mp3");
        let (want, _) = reference(&data);
        assert!(!want.is_empty());

        // A read that reports more than it was asked for is clamped.
        let mut c = Cur::new(&data);
        c.over_read = true;
        let mut m = memory(8192);
        let (r, s) = open_cb(&mut m, &c, &seekable());
        assert_eq!(r, MP3NAV_OK);
        assert!(c_all(s) == want, "over-reading read");

        // tell fails at open although seek is present: forward-only, never moved.
        let mut c = Cur::new(&data);
        c.tell_ok_calls = 0;
        assert_forward_only(&c, &want, "tell fails at open");

        // tell fails after the SEEK_END seek: forward-only, and put back.
        let mut c = Cur::new(&data);
        c.tell_ok_calls = 1;
        assert_forward_only(&c, &want, "tell fails after SEEK_END");

        // SEEK_END fails: forward-only.
        let mut c = Cur::new(&data);
        c.fail_end = true;
        assert_forward_only(&c, &want, "SEEK_END fails");

        // SEEK_END fails and so would the put-back: the failed put-back is ignored.
        let mut c = Cur::new(&data);
        (c.fail_end, c.fail_set) = (true, true);
        assert_forward_only(&c, &want, "SEEK_END and the put-back fail");

        // SEEK_END works but the put-back fails: the source is lost.
        let mut c = Cur::new(&data);
        c.fail_set = true;
        let mut m = memory(8192);
        assert_eq!(open_cb(&mut m, &c, &seekable()).0, MP3NAV_ERR_DECODE);
    }

    /// An `ERR_ARG` from open leaves `mem` alone: a live stream in it keeps working.
    #[test]
    fn open_errors_leave_memory_untouched() {
        let data = fixture("container/lame_cbr128_stereo.mp3");
        let (want, _) = reference(&data);
        let mut m = memory(8192);
        let (r, s) = open_mem(&mut m, &data);
        assert_eq!(r, MP3NAV_OK);
        let c = Cur::new(&data);
        let no_read = mp3nav_callbacks {
            read: None,
            ..seekable()
        };
        let mut out = SENTINEL as *mut mp3nav_stream;
        let p = m.as_mut_ptr().cast::<c_void>();
        let (size, small) = (m.len() * 8, mp3nav_memsize(MP3NAV_MIN_WINDOW) - 8);
        // SAFETY: `p` is the live stream's memory; the calls must reject their arguments before
        // writing to it.
        unsafe {
            assert_eq!(
                mp3nav_open(&mut out, p, size, c.ds(), &no_read),
                MP3NAV_ERR_ARG
            );
            assert_eq!(
                mp3nav_open(&mut out, p, size, c.ds(), ptr::null()),
                MP3NAV_ERR_ARG
            );
            assert_eq!(
                mp3nav_open(&mut out, p, small, c.ds(), &seekable()),
                MP3NAV_ERR_ARG
            );
            assert_eq!(
                mp3nav_open_memory(&mut out, p, size, ptr::null(), 5),
                MP3NAV_ERR_ARG
            );
            assert_eq!(
                mp3nav_open_memory(&mut out, p, small, data.as_ptr().cast(), data.len()),
                MP3NAV_ERR_ARG
            );
        }
        assert_eq!(out as usize, SENTINEL);
        assert!(c_all(s) == want, "the first stream still reads");
    }

    #[test]
    fn output_does_not_depend_on_how_input_arrives() {
        let data = fixture("container/lame_cbr128_stereo.mp3");
        let mut m = memory(8192);
        let (_, s) = open_mem(&mut m, &data);
        let want = c_all(s);
        assert!(want.len() > 100_000);
        for (window, chunk) in [(4096, 1), (4096, 777), (8192, 1000)] {
            let mut c = Cur::new(&data);
            c.chunk = chunk;
            let mut m = memory(window);
            let (r, s) = open_cb(&mut m, &c, &seekable());
            assert_eq!(r, MP3NAV_OK);
            assert!(c_all(s) == want, "window {window} chunk {chunk}");
        }
    }

    #[test]
    fn forward_only_callbacks() {
        let data = fixture("container/lame_t_cbr160.mp3");
        let mut m = memory(8192);
        let (_, s) = open_mem(&mut m, &data);
        let want = c_all(s);
        let c = Cur::new(&data);
        let mut m = memory(8192);
        let (r, s) = open_cb(&mut m, &c, &forward_only());
        assert_eq!(r, MP3NAV_OK);
        // SAFETY: `s` is open.
        unsafe {
            assert_eq!(mp3nav_seek(s, 1000), MP3NAV_ERR_UNSUP);
            assert_eq!(mp3nav_duration(s), -1);
            assert_eq!(mp3nav_duration_exact(s), 0);
        }
        assert!(c_all(s) == want && !want.is_empty());
    }

    #[test]
    fn failing_seek_callback_is_sticky() {
        let data = fixture("container/lame_cbr128_stereo.mp3");
        let c = Cur::new(&data);
        let mut m = memory(8192);
        let (r, s) = open_cb(&mut m, &c, &seekable());
        assert_eq!(r, MP3NAV_OK);
        let mut pcm = vec![0i16; 2 * 1152];
        // SAFETY: `s` is open and `pcm` holds 1152 stereo samples.
        unsafe {
            assert!(mp3nav_read(s, pcm.as_mut_ptr(), 1152) > 0);
            c.fail_seek.set(true);
            assert_eq!(mp3nav_seek(s, 40_000), MP3NAV_ERR_DECODE);
            c.fail_seek.set(false);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), 1152), MP3NAV_ERR_DECODE);
            assert_eq!(mp3nav_seek(s, 0), MP3NAV_ERR_DECODE);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), 1152), MP3NAV_ERR_DECODE);
        }
    }

    #[test]
    fn null_stream_and_bad_read_arguments() {
        let mut pcm = vec![0i16; 2 * 1152];
        // SAFETY: a null stream is allowed everywhere; the others are open or zeroed.
        unsafe {
            let nul: *mut mp3nav_stream = ptr::null_mut();
            assert_eq!(mp3nav_read(nul, pcm.as_mut_ptr(), 1152), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_seek(nul, 0), MP3NAV_ERR_ARG);
            assert_eq!(
                (
                    mp3nav_channels(nul),
                    mp3nav_rate(nul),
                    mp3nav_duration(nul),
                    mp3nav_duration_exact(nul)
                ),
                (0, 0, -1, 0)
            );
            assert_eq!((mp3nav_tell(nul), mp3nav_skipped_frames(nul)), (0, 0));
            mp3nav_close(nul);

            // Memory never opened (all zero): ERR_ARG, and no slice from an unknown length.
            let mut z = vec![0u64; mp3nav_memsize(4096).div_ceil(8)];
            let zs: *mut mp3nav_stream = z.as_mut_ptr().cast();
            assert_eq!(mp3nav_read(zs, pcm.as_mut_ptr(), 1152), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_seek(zs, 0), MP3NAV_ERR_ARG);
            assert_eq!((mp3nav_channels(zs), mp3nav_duration(zs)), (0, -1));

            let data = fixture("container/lame_cbr128_stereo.mp3");
            let mut m = memory(8192);
            let (r, s) = open_mem(&mut m, &data);
            assert_eq!(r, MP3NAV_OK);
            assert_eq!(mp3nav_read(s, ptr::null_mut(), 1152), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), 0), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), -5), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), c_int::MIN), MP3NAV_ERR_ARG);
            // Capacity counts samples per channel: 100 gives 100 stereo samples, no more.
            assert!(mp3nav_read(s, pcm.as_mut_ptr(), 1152) > 0);
            pcm.fill(0x7777);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), 100), 100);
            assert!(
                pcm[200..].iter().all(|&v| v == 0x7777),
                "wrote past capacity x channels"
            );
            // A negative seek clamps to 0, and a huge one to the duration.
            assert_eq!(mp3nav_seek(s, -50), MP3NAV_OK);
            assert_eq!(mp3nav_tell(s), 0);
            assert_eq!(mp3nav_seek(s, i64::MAX), MP3NAV_OK);
            assert_eq!(mp3nav_tell(s), mp3nav_duration(s));
            // close ends the stream: later calls see a closed one.
            mp3nav_close(s);
            assert_eq!(mp3nav_read(s, pcm.as_mut_ptr(), 1152), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_channels(s), 0);
        }
    }

    thread_local! {
        /// (stack, words) of each `test_ros` call on this thread.
        static CALLS: RefCell<Vec<(usize, c_ulong)>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "C" fn test_ros(
        job: JobFn,
        arg: *mut c_void,
        stack: *mut c_void,
        words: c_ulong,
    ) {
        CALLS.with(|c| c.borrow_mut().push((stack.addr(), words)));
        // SAFETY: the job and its argument come from the function under test.
        unsafe { job(arg) };
    }

    fn calls() -> Vec<(usize, c_ulong)> {
        CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
    }

    #[test]
    fn onstack_variants_match() {
        let data = fixture("container/lame_cbr128_stereo.mp3");
        let mut stack = vec![0u64; MP3NAV_ONSTACK_WORDS as usize / 2];
        let (sp, words) = (stack.as_mut_ptr().cast::<c_void>(), MP3NAV_ONSTACK_WORDS);
        let want_call = vec![(sp.addr(), words)];
        let ros = Some(test_ros as RosFn);
        let c = Cur::new(&data);
        let cb = seekable();
        let (mut ma, mut mb) = (memory(8192), memory(8192));
        let (ra, a) = open_cb(&mut ma, &c, &cb);
        let c2 = Cur::new(&data);
        let mut b = SENTINEL as *mut mp3nav_stream;
        calls();
        // SAFETY: same arguments as `open_cb`.
        let rb = unsafe {
            mp3nav_open_onstack(
                ros,
                sp,
                words,
                &mut b,
                mb.as_mut_ptr().cast(),
                mb.len() * 8,
                c2.ds(),
                &cb,
            )
        };
        assert_eq!((rb, calls()), (ra, want_call.clone()));
        assert_eq!(ra, MP3NAV_OK);
        // SAFETY: `a` and `b` are open streams over the same data.
        unsafe {
            let (mut pa, mut pb) = (vec![0i16; 2304], vec![0i16; 2304]);
            for _ in 0..20 {
                let na = mp3nav_read(a, pa.as_mut_ptr(), 1152);
                let nb = mp3nav_read_onstack(ros, sp, words, b, pb.as_mut_ptr(), 1152);
                assert_eq!((nb, calls()), (na, want_call.clone()));
                assert!(na > 0 && pa == pb);
            }
            let (na, nb) = (
                mp3nav_seek(a, 30_000),
                mp3nav_seek_onstack(ros, sp, words, b, 30_000),
            );
            assert_eq!((nb, calls()), (na, want_call.clone()));
            assert_eq!(na, MP3NAV_OK);
            assert_eq!(mp3nav_tell(a), mp3nav_tell(b));
            assert_eq!(c_all(a), c_all(b));
            // Without a runner there is no call.
            let mut out = SENTINEL as *mut mp3nav_stream;
            let r = mp3nav_open_onstack(
                None,
                sp,
                words,
                &mut out,
                mb.as_mut_ptr().cast(),
                mb.len() * 8,
                c2.ds(),
                &cb,
            );
            assert_eq!((r, out as usize), (MP3NAV_ERR_ARG, SENTINEL));
            assert_eq!(
                mp3nav_read_onstack(None, sp, words, b, pb.as_mut_ptr(), 1152),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_seek_onstack(None, sp, words, b, 0), MP3NAV_ERR_ARG);
            assert!(calls().is_empty());
        }

        // The frame decoder.
        let mp3 = fixture("valid/m1_cbr128_stereo_tone.mp3");
        let (mut da, mut db) = (
            vec![0u64; size_of::<Decoder>() / 8 + 1],
            vec![0u64; size_of::<Decoder>() / 8 + 1],
        );
        let (dpa, dpb) = (
            da.as_mut_ptr().cast::<Decoder>(),
            db.as_mut_ptr().cast::<Decoder>(),
        );
        let (mut pa, mut pb) = (vec![0i16; 2304], vec![0i16; 2304]);
        let (mut ua, mut ub) = (0usize, 0usize);
        let (mut ia, mut ib) = (
            crate::mp3nav_frame_info::default(),
            crate::mp3nav_frame_info::default(),
        );
        // SAFETY: zeroed memory is a fresh decoder; the buffers are big enough.
        unsafe {
            let na = crate::mp3nav_frame_decode(
                dpa,
                mp3.as_ptr(),
                mp3.len(),
                &mut ua,
                pa.as_mut_ptr(),
                2304,
                &mut ia,
            );
            let nb = crate::mp3nav_frame_decode_onstack(
                ros,
                sp,
                words,
                dpb,
                mp3.as_ptr(),
                mp3.len(),
                &mut ub,
                pb.as_mut_ptr(),
                2304,
                &mut ib,
            );
            assert_eq!((nb, calls()), (na, want_call));
            assert!(na > 0 && pa == pb && ua == ub && ia == ib);
            let r = crate::mp3nav_frame_decode_onstack(
                None,
                sp,
                words,
                dpb,
                mp3.as_ptr(),
                mp3.len(),
                &mut ub,
                pb.as_mut_ptr(),
                2304,
                &mut ib,
            );
            assert_eq!(r, crate::MP3NAV_FRAME_ARG);
        }
    }

    /// The headers compile as C (and, when there is a C++ compiler, as C++), alone and together,
    /// and carry SPEC 6.1's values. Skipped with a printed note when a compiler is not on PATH.
    #[test]
    fn headers_compile() {
        let inc = concat!(env!("CARGO_MANIFEST_DIR"), "/include");
        let checks = r#"
_Static_assert(MP3NAV_MAX_FRAME == 1152 && MP3NAV_MIN_WINDOW == 4096 && MP3NAV_DEFAULT_WINDOW == 8192, "");
_Static_assert(MP3NAV_OK == 0 && MP3NAV_ERR_FORMAT == -1 && MP3NAV_ERR_UNSUP == -2, "");
_Static_assert(MP3NAV_ERR_DECODE == -3 && MP3NAV_ERR_ARG == -4 && MP3NAV_ONSTACK_WORDS == 1024u, "");
_Static_assert(MP3NAV_DEEMPH_AUTO == 0 && MP3NAV_DEEMPH_OFF == 1 && MP3NAV_DEEMPH_5015 == 2 && MP3NAV_DEEMPH_J17 == 3, "");
_Static_assert(sizeof(mp3nav_seek_entry) == 16, "");
mp3nav_result (*p1)(mp3nav_stream **, void *, size_t, void *, const mp3nav_callbacks *) = mp3nav_open;
mp3nav_result (*p2)(mp3nav_stream **, void *, size_t, const void *, size_t) = mp3nav_open_memory;
int (*p3)(mp3nav_stream *, short *, int) = mp3nav_read;
int (*p4)(const mp3nav_stream *) = mp3nav_channels;
long (*p5)(const mp3nav_stream *) = mp3nav_rate;
long long (*p6)(const mp3nav_stream *) = mp3nav_duration;
int (*p7)(const mp3nav_stream *) = mp3nav_duration_exact;
int (*p8)(mp3nav_stream *, long long) = mp3nav_seek;
long long (*p9)(const mp3nav_stream *) = mp3nav_tell;
unsigned long (*p10)(const mp3nav_stream *) = mp3nav_skipped_frames;
void (*p11)(mp3nav_stream *) = mp3nav_close;
size_t (*p12)(size_t) = mp3nav_memsize;
int (*p13)(mp3nav_stream *, int) = mp3nav_set_plc;
int (*p14)(mp3nav_stream *, int) = mp3nav_set_deemphasis;
int (*p15)(mp3nav_stream *, mp3nav_seek_entry *, size_t) = mp3nav_build_index;
int (*p16)(mp3nav_stream *, const mp3nav_seek_entry *, size_t, long long) = mp3nav_seek_indexed;
int (*p17)(const mp3nav_frame_dec *) = mp3nav_frame_last_crc;
int (*p18)(mp3nav_frame_dec *, int) = mp3nav_frame_set_deemphasis;
mp3nav_result (*q1)(mp3nav_run_on_stack_fn, void *, unsigned long, mp3nav_stream **, void *, size_t,
                    void *, const mp3nav_callbacks *) = mp3nav_open_onstack;
int (*q2)(mp3nav_run_on_stack_fn, void *, unsigned long, mp3nav_stream *, short *, int) = mp3nav_read_onstack;
int (*q3)(mp3nav_run_on_stack_fn, void *, unsigned long, mp3nav_stream *, long long) = mp3nav_seek_onstack;
int (*q4)(mp3nav_run_on_stack_fn, void *, unsigned long, mp3nav_frame_dec *, const unsigned char *,
          size_t, size_t *, short *, size_t, mp3nav_frame_info *) = mp3nav_frame_decode_onstack;
"#;
        let alone = [
            "mp3nav.h",
            "mp3nav_onstack.h",
            "mp3nav_frame.h",
            "mp3nav_rs.h",
            "mp3nav_rs_onstack.h",
            "mp3nav_rs_frame.h",
        ];
        let all = "#include \"mp3nav_frame.h\"\n#include \"mp3nav.h\"\n#include \"mp3nav_onstack.h\"\n";
        let all_compat = "#include \"mp3nav_rs_frame.h\"\n#include \"mp3nav_rs.h\"\n#include \"mp3nav_rs_onstack.h\"\n";
        let mut sources: Vec<String> = alone
            .iter()
            .map(|h| format!("#include <stddef.h>\n#include \"{h}\"\n"))
            .collect();
        sources.push(format!("#include <stddef.h>\n{all}{checks}"));
        sources.push(format!("#include <stddef.h>\n{all_compat}{checks}"));
        let mut checked = 0;
        // (compiler, flags, whether the source may use the C-only checks)
        for (cc, flags, c_only) in [
            ("cc", ["-x", "c", "-std=c11"], true),
            ("c++", ["-x", "c++", "-std=c++11"], false),
        ] {
            for text in &sources {
                if !c_only && text.contains("_Static_assert") {
                    continue;
                }
                let spawned = std::process::Command::new(cc)
                    .args(["-fsyntax-only", "-Wall", "-Wextra", "-Werror", "-I", inc])
                    .args(flags)
                    .arg("-")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn();
                let Ok(mut child) = spawned else {
                    println!("headers_compile: no `{cc}` on PATH; its check is SKIPPED");
                    break;
                };
                std::io::Write::write_all(&mut child.stdin.take().unwrap(), text.as_bytes())
                    .unwrap();
                let out = child.wait_with_output().unwrap();
                assert!(
                    out.status.success(),
                    "{cc}: {}\n{text}",
                    String::from_utf8_lossy(&out.stderr)
                );
                checked += 1;
            }
        }
        if checked == 0 {
            println!("headers_compile: no C compiler found; the headers were NOT checked");
        }
    }

    #[test]
    fn plc_deemphasis_and_vbr_index_c_api() {
        let data = fixture("container/lame_vbr2_joint.mp3");
        let mut m = memory(8192);
        let (r, s) = open_mem(&mut m, &data);
        assert_eq!(r, MP3NAV_OK);
        unsafe {
            // Bad arguments
            assert_eq!(mp3nav_set_plc(ptr::null_mut(), 1), MP3NAV_ERR_ARG);
            assert_eq!(
                mp3nav_set_deemphasis(ptr::null_mut(), crate::MP3NAV_DEEMPH_OFF),
                MP3NAV_ERR_ARG
            );
            assert_eq!(mp3nav_set_deemphasis(s, 99), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_set_deemphasis(s, -1), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_set_plc(s, 1), MP3NAV_OK);
            assert_eq!(mp3nav_set_plc(s, 0), MP3NAV_OK);
            assert_eq!(mp3nav_set_deemphasis(s, crate::MP3NAV_DEEMPH_OFF), MP3NAV_OK);
            assert_eq!(mp3nav_set_deemphasis(s, crate::MP3NAV_DEEMPH_AUTO), MP3NAV_OK);

            // Build VBR index and perform sample-exact indexed seek.
            let mut entries = [mp3nav_seek_entry::default(); 32];
            assert_eq!(mp3nav_build_index(ptr::null_mut(), entries.as_mut_ptr(), 32), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_build_index(s, ptr::null_mut(), 32), MP3NAV_ERR_ARG);
            assert_eq!(mp3nav_build_index(s, entries.as_mut_ptr(), 0), MP3NAV_ERR_ARG);
            let cnt = mp3nav_build_index(s, entries.as_mut_ptr(), entries.len());
            assert!(cnt > 0 && (cnt as usize) <= entries.len());
            assert_eq!(mp3nav_duration_exact(s), 1);

            let full = c_all(s);
            let ch = mp3nav_channels(s) as usize;
            let target = (full.len() / ch / 2 + 231) as c_longlong;
            assert_eq!(
                mp3nav_seek_indexed(s, ptr::null(), 1, target),
                MP3NAV_ERR_ARG
            );
            // count == 0 with null entries falls back to mp3nav_seek.
            assert_eq!(mp3nav_seek_indexed(s, ptr::null(), 0, 0), MP3NAV_OK);
            assert_eq!(
                mp3nav_seek_indexed(s, entries.as_ptr(), cnt as usize, target),
                MP3NAV_OK
            );
            assert_eq!(mp3nav_tell(s), target);
            let got = c_all(s);
            let want = &full[target as usize * ch..];
            assert_eq!(got.len(), want.len());
            let max_diff = got
                .iter()
                .zip(want)
                .map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs())
                .max()
                .unwrap_or(0);
            assert!(max_diff <= 1, "C indexed seek max_diff {max_diff}");

            // Forward-only callbacks return MP3NAV_ERR_UNSUP.
            let c_fwd = Cur::new(&data);
            let cb_fwd = forward_only();
            let mut m2 = memory(8192);
            let (r2, s2) = open_cb(&mut m2, &c_fwd, &cb_fwd);
            assert_eq!(r2, MP3NAV_OK);
            assert_eq!(mp3nav_build_index(s2, entries.as_mut_ptr(), 32), MP3NAV_ERR_UNSUP);
            assert_eq!(
                mp3nav_seek_indexed(s2, entries.as_ptr(), cnt as usize, 1000),
                MP3NAV_ERR_UNSUP
            );
        }
    }
}
