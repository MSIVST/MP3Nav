//! C ABI of MP3Nav-RS (SPEC 6): MP3Nav's frame API over `mp3nav_core::decoder::Decoder`, declared
//! in `include/mp3nav_rs_frame.h`.
//!
//! The decoder lives in caller-provided memory: `mp3nav_frame_init` zeroes it and uses it in place.
//! An all-zero `Decoder` is a valid, freshly reset decoder (SPEC 3), so no `Decoder` is ever built
//! by value (it is 22 KB; SPEC T7 allows 2 KB of stack).
//!
//! The panic handler calls an undefined symbol, so every ARM link proves that no panic path is
//! left (SPEC 3).
#![cfg_attr(not(test), no_std)]
#![cfg_attr(target_arch = "arm", feature(optimize_attribute))]

use core::ffi::{c_int, c_long, c_ulong, c_void};
use core::{ptr, slice};

use mp3nav_core::decoder::{DecodeError, Decoder};
use mp3nav_core::deemphasis::DeemphasisMode;

pub mod stream;

pub const MP3NAV_FRAME_TRUNCATED: c_int = -1;
pub const MP3NAV_FRAME_BAD: c_int = -2;
pub const MP3NAV_FRAME_SMALLBUF: c_int = -3;
pub const MP3NAV_FRAME_ARG: c_int = -4;

pub const MP3NAV_DEEMPH_AUTO: c_int = 0;
pub const MP3NAV_DEEMPH_OFF: c_int = 1;
pub const MP3NAV_DEEMPH_5015: c_int = 2;
pub const MP3NAV_DEEMPH_J17: c_int = 3;

/// `mp3nav_frame_info` of the C header.
#[repr(C)]
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct mp3nav_frame_info {
    pub channels: c_int,
    /// Hz.
    pub rate: c_long,
    /// bit/s.
    pub bitrate: c_ulong,
    pub layer: c_int,
    /// 0 = MPEG-1, 1 = MPEG-2, 2 = MPEG-2.5.
    pub version: c_int,
}

/// Bytes of decoder memory: the size of `Decoder` rounded up to 8.
const MEMSIZE: usize = size_of::<Decoder>().next_multiple_of(8);
const _: () = assert!(align_of::<Decoder>() <= 8);

#[unsafe(no_mangle)]
#[optimize(size)]
pub extern "C" fn mp3nav_frame_memsize() -> usize {
    MEMSIZE
}

/// Returns `mem` as a freshly reset decoder, or null if `mem` is null, not 8-aligned or smaller
/// than `mp3nav_frame_memsize()`.
///
/// # Safety
/// `mem` is null or points to `memsize` writable bytes, used by nothing else while the decoder is.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_frame_init(mem: *mut c_void, memsize: usize) -> *mut Decoder {
    if mem.is_null() || !mem.addr().is_multiple_of(8) || memsize < MEMSIZE {
        return ptr::null_mut();
    }
    let d = mem.cast::<Decoder>();
    // SAFETY: `mem` holds MEMSIZE >= size_of::<Decoder>() writable bytes, 8-aligned (>= the
    // alignment of Decoder), and all-zero bytes are a valid Decoder (SPEC 3).
    unsafe { ptr::write_bytes(d, 0, 1) };
    d
}

/// Drops the reservoir and the filter state. A null `d` is ignored.
///
/// # Safety
/// `d` is null or a decoder returned by `mp3nav_frame_init`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_frame_reset(d: *mut Decoder) {
    if d.is_aligned() {
        // SAFETY: a non-null `d` is a decoder from mp3nav_frame_init (caller contract).
        if let Some(d) = unsafe { d.as_mut() } {
            d.reset();
        }
    }
}

/// CRC check status of the last frame decoded: `1` = OK, `0` = mismatch, `-1` = unprotected,
/// reset, or null/misaligned `d`.
///
/// # Safety
/// `d` is null or a decoder returned by `mp3nav_frame_init`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_frame_last_crc(d: *const Decoder) -> c_int {
    if !d.is_aligned() {
        return -1;
    }
    // SAFETY: a non-null, aligned `d` is a decoder from mp3nav_frame_init (caller contract).
    let Some(d) = (unsafe { d.as_ref() }) else {
        return -1;
    };
    match d.last_crc() {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    }
}

/// Sets the de-emphasis filter mode (`MP3NAV_DEEMPH_*`). Returns `0` on success or
/// `MP3NAV_FRAME_ARG` if `d` is null/misaligned or `mode` is invalid.
///
/// # Safety
/// `d` is null or a decoder returned by `mp3nav_frame_init`.
#[unsafe(no_mangle)]
#[optimize(size)]
pub unsafe extern "C" fn mp3nav_frame_set_deemphasis(d: *mut Decoder, mode: c_int) -> c_int {
    if !d.is_aligned() {
        return MP3NAV_FRAME_ARG;
    }
    let Some(mode) = u8::try_from(mode).ok().and_then(DeemphasisMode::from_u8) else {
        return MP3NAV_FRAME_ARG;
    };
    // SAFETY: a non-null, aligned `d` is a decoder from mp3nav_frame_init (caller contract).
    let Some(d) = (unsafe { d.as_mut() }) else {
        return MP3NAV_FRAME_ARG;
    };
    d.set_deemphasis(mode);
    0
}

/// Decodes the first frame at or after `input` (SPEC 6). Returns samples per channel, or a
/// `MP3NAV_FRAME_*` code; `ARG` when a pointer is null or misaligned (`info` may be null).
///
/// # Safety
/// `d` is a decoder from `mp3nav_frame_init`; `input` points to `avail` readable bytes (null only
/// with `avail` 0, the empty input), `used` to a `size_t`, `pcm` to `capacity` writable shorts,
/// and `info` is null or points to a `mp3nav_frame_info`. None of them overlaps another or the
/// decoder memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_frame_decode(
    d: *mut Decoder,
    input: *const u8,
    avail: usize,
    used: *mut usize,
    pcm: *mut i16,
    capacity: usize,
    info: *mut mp3nav_frame_info,
) -> c_int {
    if used.is_null() || !used.is_aligned() {
        return MP3NAV_FRAME_ARG;
    }
    // SAFETY: `used` is non-null and aligned, and points to a size_t (caller contract).
    let used = unsafe { &mut *used };
    *used = 0;
    if d.is_null() || !d.is_aligned() {
        return MP3NAV_FRAME_ARG;
    }
    // SPEC 6: a null `in` with `avail` 0 is the empty input (TRUNCATED, used already 0); with
    // `avail` > 0 it is ARG. Checked before `pcm` is touched.
    if input.is_null() {
        return if avail == 0 {
            MP3NAV_FRAME_TRUNCATED
        } else {
            MP3NAV_FRAME_ARG
        };
    }
    if pcm.is_null()
        || !pcm.is_aligned()
        || !info.is_aligned()
        || avail > isize::MAX as usize
        || capacity > isize::MAX as usize / 2
    {
        return MP3NAV_FRAME_ARG;
    }
    // SAFETY: non-null and aligned, sizes within isize::MAX bytes; the caller guarantees that the
    // memory is valid and that nothing overlaps.
    let (d, input, pcm) = unsafe {
        (
            &mut *d,
            slice::from_raw_parts(input, avail),
            slice::from_raw_parts_mut(pcm, capacity),
        )
    };
    let r = d.decode_frame(input, pcm);
    *used = r.used;
    match r.result {
        Ok((n, fi)) => {
            // SAFETY: `info` is aligned, and null or a mp3nav_frame_info (caller contract).
            if let Some(info) = unsafe { info.as_mut() } {
                *info = mp3nav_frame_info {
                    channels: fi.channels.into(),
                    rate: fi.sample_rate as c_long,
                    bitrate: fi.bitrate as c_ulong,
                    layer: fi.layer.into(),
                    version: fi.version.into(),
                };
            }
            n as c_int
        }
        Err(DecodeError::Truncated) => MP3NAV_FRAME_TRUNCATED,
        Err(DecodeError::Bad) => MP3NAV_FRAME_BAD,
        Err(DecodeError::SmallBuffer) => MP3NAV_FRAME_SMALLBUF,
    }
}

/// The arguments of `mp3nav_frame_decode`, and its result.
#[repr(C)]
struct DecodeJob {
    d: *mut Decoder,
    input: *const u8,
    avail: usize,
    used: *mut usize,
    pcm: *mut i16,
    capacity: usize,
    info: *mut mp3nav_frame_info,
    result: c_int,
}

unsafe extern "C" fn run_decode(arg: *mut c_void) {
    // SAFETY: `arg` is the `DecodeJob` of `mp3nav_frame_decode_onstack`; its pointers are the
    // caller's, with `mp3nav_frame_decode`'s contract.
    unsafe {
        let j = &mut *arg.cast::<DecodeJob>();
        j.result = mp3nav_frame_decode(j.d, j.input, j.avail, j.used, j.pcm, j.capacity, j.info);
    }
}

/// `mp3nav_frame_decode`, run by `ros` on the given stack (SPEC 6.1); `ARG` for a null `ros`.
///
/// # Safety
/// As `mp3nav_frame_decode`; `ros` is null or a runner that calls the job once on `stack`, which
/// holds `stack_words` words.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mp3nav_frame_decode_onstack(
    ros: Option<stream::RosFn>,
    stack: *mut c_void,
    stack_words: c_ulong,
    d: *mut Decoder,
    input: *const u8,
    avail: usize,
    used: *mut usize,
    pcm: *mut i16,
    capacity: usize,
    info: *mut mp3nav_frame_info,
) -> c_int {
    let Some(ros) = ros else {
        return MP3NAV_FRAME_ARG;
    };
    let mut job = DecodeJob {
        d,
        input,
        avail,
        used,
        pcm,
        capacity,
        info,
        result: MP3NAV_FRAME_ARG,
    };
    // SAFETY: `run_decode` takes a `DecodeJob`, which lives through the call.
    unsafe {
        ros(
            run_decode,
            ptr::addr_of_mut!(job).cast(),
            stack,
            stack_words,
        )
    };
    job.result
}

#[cfg(not(test))]
unsafe extern "C" {
    fn mp3nav_rs_panic_is_reachable() -> !;
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: intentionally undefined link-time proof symbol; any reachable panic fails the link.
    unsafe { mp3nav_rs_panic_is_reachable() }
}

#[cfg(test)]
#[allow(clippy::undocumented_unsafe_blocks)] // test calls under the functions' # Safety contracts
mod tests {
    use super::*;

    /// 8-aligned decoder memory.
    fn memory() -> Vec<u64> {
        vec![u64::MAX; MEMSIZE / 8]
    }

    fn fixture(name: &str) -> Vec<u8> {
        let dir = std::env::var_os("MP3NAV_FIXTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../libmad-arm1176-starter/tests/fixtures")
            });
        std::fs::read(dir.join("valid").join(name)).expect("fixture")
    }

    #[test]
    fn memsize_is_decoder_rounded_to_8() {
        assert_eq!(
            mp3nav_frame_memsize(),
            size_of::<Decoder>().next_multiple_of(8)
        );
        assert!(mp3nav_frame_memsize().is_multiple_of(8));
    }

    #[test]
    fn init_rejects_null_misaligned_and_small_memory() {
        let mut m = memory();
        let p = m.as_mut_ptr().cast::<c_void>();
        unsafe {
            assert!(mp3nav_frame_init(ptr::null_mut(), MEMSIZE).is_null());
            assert!(mp3nav_frame_init(p.byte_add(4), MEMSIZE - 8).is_null());
            assert!(mp3nav_frame_init(p, MEMSIZE - 1).is_null());
            assert_eq!(mp3nav_frame_init(p, MEMSIZE).cast::<c_void>(), p);
        }
        // The decoder's bytes are zeroed (the memory was all ones).
        let bytes = unsafe { slice::from_raw_parts(p.cast::<u8>(), size_of::<Decoder>()) };
        assert!(bytes.iter().all(|&b| b == 0));
    }

    #[test]
    fn decode_rejects_bad_arguments_and_sets_used() {
        let mut m = memory();
        let d = unsafe { mp3nav_frame_init(m.as_mut_ptr().cast(), MEMSIZE) };
        let data = fixture("m1_cbr128_stereo_tone.mp3");
        let mut pcm = vec![0i16; 2 * 1152 + 1];
        let mut used = 99usize;
        let mut info = mp3nav_frame_info::default();
        let (inp, n, out, cap) = (data.as_ptr(), data.len(), pcm.as_mut_ptr(), 2 * 1152);
        unsafe {
            assert_eq!(
                mp3nav_frame_decode(d, inp, n, ptr::null_mut(), out, cap, &mut info),
                MP3NAV_FRAME_ARG
            );
            for (dd, i, o) in [
                (ptr::null_mut(), inp, out),
                (d, ptr::null(), out),
                (d, inp, ptr::null_mut()),
                (d, inp, out.byte_add(1)),
            ] {
                used = 99;
                assert_eq!(
                    mp3nav_frame_decode(dd, i, n, &mut used, o, cap, &mut info),
                    MP3NAV_FRAME_ARG
                );
                assert_eq!(used, 0);
            }
            let bad_info = (&mut info as *mut mp3nav_frame_info).byte_add(1);
            assert_eq!(
                mp3nav_frame_decode(d, inp, n, &mut used, out, cap, bad_info),
                MP3NAV_FRAME_ARG
            );
            assert_eq!(
                mp3nav_frame_decode(d, inp, 0, &mut used, out, cap, &mut info),
                MP3NAV_FRAME_TRUNCATED
            );
            assert_eq!(used, 0);
            assert_eq!(
                mp3nav_frame_decode(d, inp, n, &mut used, out, 100, &mut info),
                MP3NAV_FRAME_SMALLBUF
            );
            assert!(used >= 1);
            mp3nav_frame_reset(ptr::null_mut());
        }
    }

    /// The C API gives what `Decoder::decode_frame` gives, frame by frame, with info filled.
    #[test]
    fn decode_matches_decoder() {
        let data = fixture("m2_cbr64_22k_mono_sweep.mp3");
        let mut m = memory();
        let d = unsafe { mp3nav_frame_init(m.as_mut_ptr().cast(), MEMSIZE) };
        let mut reference = Box::new(Decoder::new());
        let (mut a, mut b) = (vec![0i16; 2 * 1152], vec![0i16; 2 * 1152]);
        let (mut pos, mut frames) = (0, 0);
        while pos < data.len() {
            let r = reference.decode_frame(&data[pos..], &mut a);
            let (mut used, mut info) = (0usize, mp3nav_frame_info::default());
            let n = unsafe {
                mp3nav_frame_decode(
                    d,
                    data[pos..].as_ptr(),
                    data.len() - pos,
                    &mut used,
                    b.as_mut_ptr(),
                    b.len(),
                    &mut info,
                )
            };
            assert_eq!(used, r.used);
            match r.result {
                Ok((samples, fi)) => {
                    assert_eq!(n, samples as c_int);
                    assert_eq!(
                        (info.channels, info.rate, info.bitrate),
                        (1, 22_050, 64_000)
                    );
                    assert_eq!(
                        (info.layer, info.version),
                        (fi.layer.into(), fi.version.into())
                    );
                    assert_eq!(a[..samples], b[..samples]);
                    frames += 1;
                }
                Err(DecodeError::Truncated) => {
                    assert_eq!(n, MP3NAV_FRAME_TRUNCATED);
                    break;
                }
                Err(e) => panic!("{e:?} at {pos}"),
            }
            pos += used;
        }
        assert!(frames > 50, "{frames} frames");
        unsafe { mp3nav_frame_reset(d) };
    }

    /// Layer II frames decode through the C API, with `layer` 2 and `version` 0 (MPEG-1) in the info.
    #[test]
    fn c_api_decodes_layer2() {
        let data = fixture("l2_m1_192_stereo_sweep.mp3");
        let mut m = memory();
        let d = unsafe { mp3nav_frame_init(m.as_mut_ptr().cast(), MEMSIZE) };
        let mut pcm = vec![0i16; 2 * 1152];
        let (mut pos, mut frames) = (0, 0);
        while pos < data.len() {
            let (mut used, mut info) = (0usize, mp3nav_frame_info::default());
            let n = unsafe {
                mp3nav_frame_decode(
                    d,
                    data[pos..].as_ptr(),
                    data.len() - pos,
                    &mut used,
                    pcm.as_mut_ptr(),
                    pcm.len(),
                    &mut info,
                )
            };
            if n == MP3NAV_FRAME_TRUNCATED {
                break;
            }
            assert_eq!(n, 1152, "frame at {pos}");
            assert_eq!(
                (
                    info.layer,
                    info.version,
                    info.channels,
                    info.rate,
                    info.bitrate
                ),
                (2, 0, 2, 44_100, 192_000)
            );
            pos += used;
            frames += 1;
        }
        assert!(frames > 50, "{frames} frames");
    }

    unsafe extern "C" fn run_here(
        job: stream::JobFn,
        arg: *mut c_void,
        _stack: *mut c_void,
        _words: c_ulong,
    ) {
        unsafe { job(arg) }
    }

    /// SPEC 6: `in` null with `avail` 0 is the empty input (TRUNCATED, used 0); with `avail` > 0
    /// it is ARG. The onstack variant reports the same.
    #[test]
    fn null_empty_input_is_truncated() {
        let mut m = memory();
        let d = unsafe { mp3nav_frame_init(m.as_mut_ptr().cast(), MEMSIZE) };
        let mut pcm = vec![0i16; 2 * 1152];
        let mut used = 99usize;
        unsafe {
            assert_eq!(
                mp3nav_frame_decode(
                    d,
                    ptr::null(),
                    0,
                    &mut used,
                    pcm.as_mut_ptr(),
                    pcm.len(),
                    ptr::null_mut()
                ),
                MP3NAV_FRAME_TRUNCATED
            );
            assert_eq!(used, 0);
            assert_eq!(
                mp3nav_frame_decode(
                    d,
                    ptr::null(),
                    5,
                    &mut used,
                    pcm.as_mut_ptr(),
                    pcm.len(),
                    ptr::null_mut()
                ),
                MP3NAV_FRAME_ARG
            );
            assert_eq!(used, 0);
            let mut stack = [0u64; 64];
            assert_eq!(
                mp3nav_frame_decode_onstack(
                    Some(run_here),
                    stack.as_mut_ptr().cast(),
                    stack.len() as c_ulong,
                    d,
                    ptr::null(),
                    0,
                    &mut used,
                    pcm.as_mut_ptr(),
                    pcm.len(),
                    ptr::null_mut(),
                ),
                MP3NAV_FRAME_TRUNCATED
            );
            assert_eq!(used, 0);
            assert_eq!(
                mp3nav_frame_decode_onstack(
                    Some(run_here),
                    stack.as_mut_ptr().cast(),
                    stack.len() as c_ulong,
                    d,
                    ptr::null(),
                    5,
                    &mut used,
                    pcm.as_mut_ptr(),
                    pcm.len(),
                    ptr::null_mut(),
                ),
                MP3NAV_FRAME_ARG
            );
            assert_eq!(used, 0);
        }
    }

    #[test]
    fn frame_last_crc_and_deemphasis_c_api() {
        let mut m = memory();
        let d = unsafe { mp3nav_frame_init(m.as_mut_ptr().cast(), MEMSIZE) };
        let mut prot = fixture("m1_cbr128_crc_tone.mp3");
        let mut pcm = vec![0i16; 2 * 1152];
        let mut used = 0usize;
        unsafe {
            assert_eq!(mp3nav_frame_last_crc(ptr::null()), -1);
            assert_eq!(mp3nav_frame_last_crc(d), -1);
            let n = mp3nav_frame_decode(
                d,
                prot.as_ptr(),
                prot.len(),
                &mut used,
                pcm.as_mut_ptr(),
                pcm.len(),
                ptr::null_mut(),
            );
            assert!(n > 0);
            assert_eq!(mp3nav_frame_last_crc(d), 1);

            // Corrupt stored CRC byte: frame still decodes, last_crc reports 0.
            prot[4] ^= 0xFF;
            mp3nav_frame_reset(d);
            assert_eq!(mp3nav_frame_last_crc(d), -1);
            let n2 = mp3nav_frame_decode(
                d,
                prot.as_ptr(),
                prot.len(),
                &mut used,
                pcm.as_mut_ptr(),
                pcm.len(),
                ptr::null_mut(),
            );
            assert!(n2 > 0);
            assert_eq!(mp3nav_frame_last_crc(d), 0);

            // De-emphasis mode argument validation and Force5015 effect.
            assert_eq!(mp3nav_frame_set_deemphasis(ptr::null_mut(), MP3NAV_DEEMPH_OFF), MP3NAV_FRAME_ARG);
            assert_eq!(mp3nav_frame_set_deemphasis(d, -1), MP3NAV_FRAME_ARG);
            assert_eq!(mp3nav_frame_set_deemphasis(d, 4), MP3NAV_FRAME_ARG);
            assert_eq!(mp3nav_frame_set_deemphasis(d, MP3NAV_DEEMPH_5015), 0);
            let mut pcm_de = vec![0i16; 2 * 1152];
            mp3nav_frame_reset(d);
            let n3 = mp3nav_frame_decode(
                d,
                prot.as_ptr(),
                prot.len(),
                &mut used,
                pcm_de.as_mut_ptr(),
                pcm_de.len(),
                ptr::null_mut(),
            );
            assert_eq!(n3, n2);
            assert_ne!(pcm[..n2 as usize * 2], pcm_de[..n3 as usize * 2]);
            assert_eq!(mp3nav_frame_set_deemphasis(d, MP3NAV_DEEMPH_AUTO), 0);
        }
    }
}
