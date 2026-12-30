use std::f32::consts::PI;

#[cfg_attr(not(windows), allow(dead_code))]
const FFT_LEN: usize = 1024;

/// Instantaneous stereo peak, RMS, and clip status for the studio `Meters` visualizer.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeterSnapshot {
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
    pub clip_l: bool,
    pub clip_r: bool,
}

/// In-place iterative radix-2 Cooley-Tukey FFT on power-of-two buffers (`re.len() == im.len()`).
#[cfg_attr(not(windows), allow(dead_code))]
fn fft_radix2(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert_eq!(n, im.len());
    debug_assert!(n.is_power_of_two());

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Butterfly stages.
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let ang = -2.0 * PI / (len as f32);
        let wlen_r = ang.cos();
        let wlen_i = ang.sin();
        let mut start = 0usize;
        while start < n {
            let mut wr = 1.0f32;
            let mut wi = 0.0f32;
            for k in 0..half {
                let u_idx = start + k;
                let v_idx = u_idx + half;
                let vr = re[v_idx] * wr - im[v_idx] * wi;
                let vi = re[v_idx] * wi + im[v_idx] * wr;
                let ur = re[u_idx];
                let ui = im[u_idx];
                re[u_idx] = ur + vr;
                im[u_idx] = ui + vi;
                re[v_idx] = ur - vr;
                im[v_idx] = ui - vi;
                let next_wr = wr * wlen_r - wi * wlen_i;
                wi = wr * wlen_i + wi * wlen_r;
                wr = next_wr;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Compute log-spaced dB-normalized spectrum bars `[0.0, 1.0]` (over `-54..0 dBFS`) from a
/// `FFT_LEN`-sample mono buffer (`[-1.0, 1.0]`).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn compute_spectrum_bars(samples: &[f32; FFT_LEN], sample_rate: u32, out_bars: &mut [f32]) {
    if out_bars.is_empty() || sample_rate == 0 {
        return;
    }
    let mut re = [0.0f32; FFT_LEN];
    let mut im = [0.0f32; FFT_LEN];
    let inv_n_minus_1 = 1.0 / ((FFT_LEN - 1) as f32);
    for (i, &s) in samples.iter().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * PI * (i as f32) * inv_n_minus_1).cos());
        re[i] = s * w;
    }
    fft_radix2(&mut re, &mut im);

    let nyquist = (sample_rate as f32) * 0.5;
    let f_min = 50.0f32.min(nyquist * 0.25).max(20.0);
    let f_max = (nyquist * 0.92).min(16_000.0).max(f_min * 2.0);
    let ratio = f_max / f_min;
    let bin_hz = (sample_rate as f32) / (FFT_LEN as f32);
    let max_bin = FFT_LEN / 2 - 1;
    // Hann window coherent gain is 0.5; single-sided amplitude is 2/N -> scale by 4/N.
    let norm = 4.0 / (FFT_LEN as f32);
    let n_bars = out_bars.len() as f32;

    for (b, dst) in out_bars.iter_mut().enumerate() {
        let f_lo = f_min * ratio.powf((b as f32) / n_bars);
        let f_hi = f_min * ratio.powf(((b + 1) as f32) / n_bars);
        let k0 = ((f_lo / bin_hz).floor() as usize).clamp(1, max_bin);
        let k1 = ((f_hi / bin_hz).ceil() as usize).clamp(k0, max_bin);
        let mut mag = 0.0f32;
        for k in k0..=k1 {
            let m = (re[k] * re[k] + im[k] * im[k]).sqrt() * norm;
            if m > mag {
                mag = m;
            }
        }
        let db = 20.0 * mag.max(1e-5).log10();
        *dst = ((db + 54.0) / 54.0).clamp(0.0, 1.0);
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;

    use super::{FFT_LEN, MeterSnapshot, compute_spectrum_bars};

    const WAVE_MAPPER: u32 = u32::MAX;
    const WAVE_FORMAT_PCM: u16 = 1;
    const CALLBACK_NULL: u32 = 0;

    const WHDR_DONE: u32 = 0x0000_0001;
    const WHDR_PREPARED: u32 = 0x0000_0002;

    const TIME_MS: u32 = 0x0001;
    const TIME_SAMPLES: u32 = 0x0002;
    const TIME_BYTES: u32 = 0x0004;

    const MMSYSERR_NOERROR: u32 = 0;

    const NUM_BUFS: usize = 8;
    pub const WAVE_RING_LEN: usize = 32_768;
    const WAVE_RING_MASK: usize = WAVE_RING_LEN - 1;

    #[allow(clippy::upper_case_acronyms)]
    type HWAVEOUT = *mut c_void;
    #[allow(clippy::upper_case_acronyms)]
    type MMRESULT = u32;

    /// Matches `WAVEFORMATEX` under `mmsystem.h` (`pshpack1.h`, 18 bytes).
    #[repr(C, packed)]
    #[derive(Clone, Copy)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    /// Matches `WAVEHDR` on x86_64 Windows (48 bytes, naturally aligned & identical under pack(1)).
    #[repr(C)]
    struct WaveHdr {
        lp_data: *mut u8,
        dw_buffer_length: u32,
        dw_bytes_recorded: u32,
        dw_user: usize,
        dw_flags: u32,
        dw_loops: u32,
        lp_next: *mut WaveHdr,
        reserved: usize,
    }

    /// Matches `MMTIME` (12 bytes).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MmTime {
        w_type: u32,
        val: u32,
        _pad: u32,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveOutOpen(
            phwo: *mut HWAVEOUT,
            u_device_id: u32,
            pwfx: *const WaveFormatEx,
            dw_callback: usize,
            dw_instance: usize,
            fdw_open: u32,
        ) -> MMRESULT;
        fn waveOutClose(hwo: HWAVEOUT) -> MMRESULT;
        fn waveOutPrepareHeader(hwo: HWAVEOUT, pwh: *mut WaveHdr, cbwh: u32) -> MMRESULT;
        fn waveOutUnprepareHeader(hwo: HWAVEOUT, pwh: *mut WaveHdr, cbwh: u32) -> MMRESULT;
        fn waveOutWrite(hwo: HWAVEOUT, pwh: *mut WaveHdr, cbwh: u32) -> MMRESULT;
        fn waveOutPause(hwo: HWAVEOUT) -> MMRESULT;
        fn waveOutRestart(hwo: HWAVEOUT) -> MMRESULT;
        fn waveOutReset(hwo: HWAVEOUT) -> MMRESULT;
        fn waveOutGetPosition(hwo: HWAVEOUT, pmmt: *mut MmTime, cbmmt: u32) -> MMRESULT;
    }

    struct BufferSlot {
        hdr: Box<WaveHdr>,
        data: Box<[i16]>,
        in_flight: bool,
    }

    impl BufferSlot {
        fn new(max_i16: usize) -> Self {
            let mut data = vec![0i16; max_i16].into_boxed_slice();
            let hdr = Box::new(WaveHdr {
                lp_data: data.as_mut_ptr().cast::<u8>(),
                dw_buffer_length: 0,
                dw_bytes_recorded: 0,
                dw_user: 0,
                dw_flags: 0,
                dw_loops: 0,
                lp_next: ptr::null_mut(),
                reserved: 0,
            });
            Self {
                hdr,
                data,
                in_flight: false,
            }
        }
    }

    /// Multi-buffered WinMM audio output with sample-accurate playback cursor and waveform ring.
    pub struct AudioOut {
        hwo: HWAVEOUT,
        sample_rate: u32,
        channels: u16,
        block_align: u16,
        chunk_samples: usize,
        slots: Vec<BufferSlot>,
        paused: bool,
        written_since_reset: u64,
        last_raw_u32: u32,
        wrap_samples: u64,
        ring_l: Box<[i16; WAVE_RING_LEN]>,
        ring_r: Box<[i16; WAVE_RING_LEN]>,
    }

    impl AudioOut {
        pub fn open(sample_rate: u32, channels: u8) -> Result<Self, String> {
            let ch = u16::from(channels.clamp(1, 2));
            let block_align = ch * 2;
            let wfx = WaveFormatEx {
                w_format_tag: WAVE_FORMAT_PCM,
                n_channels: ch,
                n_samples_per_sec: sample_rate,
                n_avg_bytes_per_sec: sample_rate.saturating_mul(u32::from(block_align)),
                n_block_align: block_align,
                w_bits_per_sample: 16,
                cb_size: 0,
            };
            let mut hwo: HWAVEOUT = ptr::null_mut();
            // SAFETY: `wfx` is valid for the duration of the call; `hwo` receives the device handle.
            let rc = unsafe { waveOutOpen(&mut hwo, WAVE_MAPPER, &wfx, 0, 0, CALLBACK_NULL) };
            if rc != MMSYSERR_NOERROR || hwo.is_null() {
                return Err(format!(
                    "waveOutOpen failed (code {rc}) for {sample_rate} Hz, {ch} ch"
                ));
            }

            // Keep ~25 ms per buffer across sample rates (8 kHz .. 48 kHz), capped at 1 MP3 frame.
            let chunk_samples = ((sample_rate as usize) / 40).clamp(256, 1152);
            let max_i16 = chunk_samples * usize::from(ch);
            let mut slots = Vec::with_capacity(NUM_BUFS);
            for _ in 0..NUM_BUFS {
                slots.push(BufferSlot::new(max_i16));
            }

            Ok(Self {
                hwo,
                sample_rate,
                channels: ch,
                block_align,
                chunk_samples,
                slots,
                paused: false,
                written_since_reset: 0,
                last_raw_u32: 0,
                wrap_samples: 0,
                ring_l: vec![0i16; WAVE_RING_LEN].into_boxed_slice().try_into().unwrap(),
                ring_r: vec![0i16; WAVE_RING_LEN].into_boxed_slice().try_into().unwrap(),
            })
        }

        pub fn chunk_samples(&self) -> usize {
            self.chunk_samples
        }

        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }

        pub fn channels(&self) -> u16 {
            self.channels
        }

        pub fn is_paused(&self) -> bool {
            self.paused
        }

        /// Reclaim completed buffers and return the index of a free slot if any is ready.
        pub fn next_free_slot(&mut self) -> Option<usize> {
            for (idx, slot) in self.slots.iter_mut().enumerate() {
                if !slot.in_flight {
                    return Some(idx);
                }
                // SAFETY: WinMM sets WHDR_DONE on the stable `Box<WaveHdr>` when playback finishes.
                let flags = unsafe { ptr::read_volatile(&slot.hdr.dw_flags) };
                if (flags & WHDR_DONE) != 0 {
                    if (flags & WHDR_PREPARED) != 0 {
                        // SAFETY: Buffer is done; unprepare before reusing.
                        unsafe {
                            waveOutUnprepareHeader(
                                self.hwo,
                                slot.hdr.as_mut(),
                                size_of::<WaveHdr>() as u32,
                            );
                        }
                    }
                    slot.in_flight = false;
                    return Some(idx);
                }
            }
            None
        }

        /// True if any audio buffer is still queued with WinMM.
        pub fn has_in_flight(&mut self) -> bool {
            let mut active = false;
            for slot in &mut self.slots {
                if !slot.in_flight {
                    continue;
                }
                // SAFETY: Volatile read of driver-updated flags.
                let flags = unsafe { ptr::read_volatile(&slot.hdr.dw_flags) };
                if (flags & WHDR_DONE) != 0 {
                    if (flags & WHDR_PREPARED) != 0 {
                        // SAFETY: Buffer is done; unprepare cleanly.
                        unsafe {
                            waveOutUnprepareHeader(
                                self.hwo,
                                slot.hdr.as_mut(),
                                size_of::<WaveHdr>() as u32,
                            );
                        }
                    }
                    slot.in_flight = false;
                } else {
                    active = true;
                }
            }
            active
        }

        /// Queue interleaved PCM (`samples_per_ch * channels` elements) into free `slot_idx`.
        /// Records pre-volume PCM into the waveform ring and applies perceptual software gain.
        pub fn submit(
            &mut self,
            slot_idx: usize,
            pcm: &[i16],
            samples_per_ch: usize,
            volume_pct: u8,
            muted: bool,
        ) -> Result<(), String> {
            let ch = usize::from(self.channels);
            let count = samples_per_ch * ch;
            let slot = &mut self.slots[slot_idx];
            debug_assert!(!slot.in_flight);
            debug_assert!(count <= slot.data.len());
            debug_assert!(count <= pcm.len());

            // Push pre-volume samples into the synced waveform ring.
            let mut cursor = self.written_since_reset;
            if ch == 2 {
                for &[l, r] in pcm[..count].as_chunks::<2>().0 {
                    let i = (cursor as usize) & WAVE_RING_MASK;
                    self.ring_l[i] = l;
                    self.ring_r[i] = r;
                    cursor += 1;
                }
            } else {
                for &s in &pcm[..count] {
                    let i = (cursor as usize) & WAVE_RING_MASK;
                    self.ring_l[i] = s;
                    self.ring_r[i] = s;
                    cursor += 1;
                }
            }
            self.written_since_reset = cursor;

            // Perceptual volume curve (quadratic gain in Q15: 0..=32768).
            let gain_q15: i32 = if muted || volume_pct == 0 {
                0
            } else if volume_pct >= 100 {
                32_768
            } else {
                let v = i32::from(volume_pct);
                (v * v * 32_768 + 5_000) / 10_000
            };

            if gain_q15 == 32_768 {
                slot.data[..count].copy_from_slice(&pcm[..count]);
            } else if gain_q15 == 0 {
                slot.data[..count].fill(0);
            } else {
                for (dst, &src) in slot.data[..count].iter_mut().zip(&pcm[..count]) {
                    *dst = ((i32::from(src) * gain_q15) >> 15) as i16;
                }
            }

            slot.hdr.lp_data = slot.data.as_mut_ptr().cast::<u8>();
            slot.hdr.dw_buffer_length = (count * size_of::<i16>()) as u32;
            slot.hdr.dw_flags = 0;
            slot.hdr.dw_loops = 0;

            // SAFETY: `slot.hdr` and `slot.data` are heap-pinned in `Box` and stay valid until unprepared.
            unsafe {
                let rc =
                    waveOutPrepareHeader(self.hwo, slot.hdr.as_mut(), size_of::<WaveHdr>() as u32);
                if rc != MMSYSERR_NOERROR {
                    return Err(format!("waveOutPrepareHeader failed (code {rc})"));
                }
                let rc = waveOutWrite(self.hwo, slot.hdr.as_mut(), size_of::<WaveHdr>() as u32);
                if rc != MMSYSERR_NOERROR {
                    waveOutUnprepareHeader(
                        self.hwo,
                        slot.hdr.as_mut(),
                        size_of::<WaveHdr>() as u32,
                    );
                    return Err(format!("waveOutWrite failed (code {rc})"));
                }
            }
            slot.in_flight = true;
            Ok(())
        }

        pub fn set_paused(&mut self, pause: bool) {
            if self.paused == pause {
                return;
            }
            // SAFETY: `hwo` is a valid open `HWAVEOUT`.
            let rc = unsafe {
                if pause {
                    waveOutPause(self.hwo)
                } else {
                    waveOutRestart(self.hwo)
                }
            };
            if rc == MMSYSERR_NOERROR {
                self.paused = pause;
            }
        }

        /// Flush all queued buffers immediately (used on seek / track change).
        /// Preserves the paused state after resetting.
        pub fn flush(&mut self) {
            let was_paused = self.paused;
            // SAFETY: `waveOutReset` stops playback, resets position to 0, and marks all buffers done.
            unsafe {
                waveOutReset(self.hwo);
            }
            for slot in &mut self.slots {
                // SAFETY: Volatile read after `waveOutReset`.
                let flags = unsafe { ptr::read_volatile(&slot.hdr.dw_flags) };
                if (flags & WHDR_PREPARED) != 0 {
                    // SAFETY: All buffers were returned by `waveOutReset`.
                    unsafe {
                        waveOutUnprepareHeader(
                            self.hwo,
                            slot.hdr.as_mut(),
                            size_of::<WaveHdr>() as u32,
                        );
                    }
                }
                slot.in_flight = false;
            }
            self.written_since_reset = 0;
            self.last_raw_u32 = 0;
            self.wrap_samples = 0;
            self.ring_l.fill(0);
            self.ring_r.fill(0);
            self.paused = false;
            if was_paused {
                self.set_paused(true);
            }
        }

        /// Samples per channel played by the audio device since the last `flush()`.
        pub fn played_since_reset(&mut self) -> u64 {
            let mut mmt = MmTime {
                w_type: TIME_SAMPLES,
                val: 0,
                _pad: 0,
            };
            // SAFETY: `mmt` is valid `MMTIME` of size 12.
            let rc = unsafe { waveOutGetPosition(self.hwo, &mut mmt, size_of::<MmTime>() as u32) };
            if rc != MMSYSERR_NOERROR {
                return self.written_since_reset;
            }
            let raw_u32 = mmt.val;
            let samples_delta_base = match mmt.w_type {
                TIME_SAMPLES => {
                    if raw_u32 < self.last_raw_u32 && self.last_raw_u32 - raw_u32 > 0x8000_0000 {
                        self.wrap_samples = self.wrap_samples.saturating_add(1u64 << 32);
                    }
                    self.last_raw_u32 = raw_u32;
                    self.wrap_samples + u64::from(raw_u32)
                }
                TIME_BYTES => {
                    if raw_u32 < self.last_raw_u32 && self.last_raw_u32 - raw_u32 > 0x8000_0000 {
                        self.wrap_samples = self.wrap_samples.saturating_add(1u64 << 32);
                    }
                    self.last_raw_u32 = raw_u32;
                    (self.wrap_samples + u64::from(raw_u32)) / u64::from(self.block_align).max(1)
                }
                TIME_MS => u64::from(raw_u32) * u64::from(self.sample_rate) / 1000,
                _ => self.written_since_reset,
            };
            samples_delta_base.min(self.written_since_reset)
        }

        /// Find a rising zero-crossing start for stable oscilloscope display.
        fn scope_trigger_start(&self, played: u64, avail: usize) -> (u64, usize) {
            let win_len = ((self.sample_rate as usize) / 45).clamp(256, 1024).min(avail);
            let search_span = (win_len / 2).min(avail.saturating_sub(win_len));
            let default_start = played - win_len as u64;
            let mut trigger_start = default_start;

            if search_span >= 2 {
                let earliest = default_start - search_span as u64;
                let mono_at = |pos: u64| -> i32 {
                    let idx = (pos as usize) & WAVE_RING_MASK;
                    (i32::from(self.ring_l[idx]) + i32::from(self.ring_r[idx])) >> 1
                };
                let mut prev = mono_at(default_start);
                for back in 1..=search_span {
                    let pos = default_start - back as u64;
                    let cur = mono_at(pos);
                    if cur <= 0 && prev > 0 {
                        trigger_start = pos;
                        break;
                    }
                    prev = cur;
                    if pos <= earliest {
                        break;
                    }
                }
            }
            (trigger_start, win_len)
        }

        /// Measure stereo peak, RMS, and clip flags over the most recent ~45 ms ending at `played`.
        pub fn snapshot_meters(&self, played: u64) -> MeterSnapshot {
            let avail = played.min(WAVE_RING_LEN as u64) as usize;
            if avail < 8 {
                return MeterSnapshot::default();
            }
            let meter_n = ((self.sample_rate as usize) / 22).clamp(64, avail);
            let meter_start = played - meter_n as u64;
            let mut peak_l = 0i32;
            let mut peak_r = 0i32;
            let mut sum_sq_l = 0.0f64;
            let mut sum_sq_r = 0.0f64;
            let mut clip_l = false;
            let mut clip_r = false;

            for k in 0..meter_n {
                let idx = ((meter_start + k as u64) as usize) & WAVE_RING_MASK;
                let sl = i32::from(self.ring_l[idx]);
                let sr = i32::from(self.ring_r[idx]);
                let al = sl.abs();
                let ar = sr.abs();
                if al > peak_l {
                    peak_l = al;
                }
                if ar > peak_r {
                    peak_r = ar;
                }
                if al >= 32_760 {
                    clip_l = true;
                }
                if ar >= 32_760 {
                    clip_r = true;
                }
                let fl = f64::from(sl) / 32768.0;
                let fr = f64::from(sr) / 32768.0;
                sum_sq_l += fl * fl;
                sum_sq_r += fr * fr;
            }
            let inv_n = 1.0 / (meter_n as f64);
            MeterSnapshot {
                peak_l: (peak_l as f32 / 32768.0).clamp(0.0, 1.0),
                peak_r: (peak_r as f32 / 32768.0).clamp(0.0, 1.0),
                rms_l: (sum_sq_l * inv_n).sqrt().clamp(0.0, 1.0) as f32,
                rms_r: (sum_sq_r * inv_n).sqrt().clamp(0.0, 1.0) as f32,
                clip_l,
                clip_r,
            }
        }

        /// Sample a zero-crossing-triggered oscilloscope window ending near the live playback cursor.
        pub fn snapshot_scope(&self, played: u64, out_mono: &mut [f32]) -> (f32, f32) {
            let avail = played.min(WAVE_RING_LEN as u64) as usize;
            if avail < 8 || out_mono.is_empty() {
                out_mono.fill(0.0);
                return (0.0, 0.0);
            }

            let m = self.snapshot_meters(played);
            let (trigger_start, win_len) = self.scope_trigger_start(played, avail);

            let cols = out_mono.len();
            for (c, dst) in out_mono.iter_mut().enumerate() {
                let s0 = (c * win_len) / cols;
                let s1 = (((c + 1) * win_len) / cols).max(s0 + 1).min(win_len);
                let mut best = 0i32;
                for k in s0..s1 {
                    let idx = ((trigger_start + k as u64) as usize) & WAVE_RING_MASK;
                    let v = (i32::from(self.ring_l[idx]) + i32::from(self.ring_r[idx])) >> 1;
                    if v.abs() > best.abs() {
                        best = v;
                    }
                }
                *dst = (best as f32 / 32768.0).clamp(-1.0, 1.0);
            }

            (m.peak_l, m.peak_r)
        }

        /// Sample phase-locked Left & Right oscilloscope traces for `OscStereo`.
        pub fn snapshot_stereo_scope(
            &self,
            played: u64,
            out_l: &mut [f32],
            out_r: &mut [f32],
        ) -> (f32, f32) {
            let avail = played.min(WAVE_RING_LEN as u64) as usize;
            let cols = out_l.len().min(out_r.len());
            if avail < 8 || cols == 0 {
                out_l.fill(0.0);
                out_r.fill(0.0);
                return (0.0, 0.0);
            }

            let m = self.snapshot_meters(played);
            let (trigger_start, win_len) = self.scope_trigger_start(played, avail);

            for c in 0..cols {
                let s0 = (c * win_len) / cols;
                let s1 = (((c + 1) * win_len) / cols).max(s0 + 1).min(win_len);
                let mut best_l = 0i32;
                let mut best_r = 0i32;
                for k in s0..s1 {
                    let idx = ((trigger_start + k as u64) as usize) & WAVE_RING_MASK;
                    let vl = i32::from(self.ring_l[idx]);
                    let vr = i32::from(self.ring_r[idx]);
                    if vl.abs() > best_l.abs() {
                        best_l = vl;
                    }
                    if vr.abs() > best_r.abs() {
                        best_r = vr;
                    }
                }
                out_l[c] = (best_l as f32 / 32768.0).clamp(-1.0, 1.0);
                out_r[c] = (best_r as f32 / 32768.0).clamp(-1.0, 1.0);
            }

            (m.peak_l, m.peak_r)
        }

        /// Sample a scrolling symmetric amplitude envelope over the latest ~0.35 s ending at `played`.
        pub fn snapshot_envelope(&self, played: u64, out_env: &mut [f32]) -> (f32, f32) {
            let avail = played.min(WAVE_RING_LEN as u64) as usize;
            if avail < 8 || out_env.is_empty() {
                out_env.fill(0.0);
                return (0.0, 0.0);
            }

            let m = self.snapshot_meters(played);
            let span = ((self.sample_rate as usize) * 35 / 100)
                .clamp(512, WAVE_RING_LEN)
                .min(avail);
            let start = played - span as u64;
            let cols = out_env.len();
            for (c, dst) in out_env.iter_mut().enumerate() {
                let s0 = (c * span) / cols;
                let s1 = (((c + 1) * span) / cols).max(s0 + 1).min(span);
                let mut peak = 0i32;
                for k in s0..s1 {
                    let idx = ((start + k as u64) as usize) & WAVE_RING_MASK;
                    let v = i32::from(self.ring_l[idx])
                        .abs()
                        .max(i32::from(self.ring_r[idx]).abs());
                    if v > peak {
                        peak = v;
                    }
                }
                *dst = (peak as f32 / 32768.0).clamp(0.0, 1.0);
            }

            (m.peak_l, m.peak_r)
        }

        /// Sample separate Left and Right scrolling amplitude envelopes over ~0.35 s for `Stereo`.
        pub fn snapshot_stereo_envelope(
            &self,
            played: u64,
            out_l: &mut [f32],
            out_r: &mut [f32],
        ) -> (f32, f32) {
            let avail = played.min(WAVE_RING_LEN as u64) as usize;
            let cols = out_l.len().min(out_r.len());
            if avail < 8 || cols == 0 {
                out_l.fill(0.0);
                out_r.fill(0.0);
                return (0.0, 0.0);
            }

            let m = self.snapshot_meters(played);
            let span = ((self.sample_rate as usize) * 35 / 100)
                .clamp(512, WAVE_RING_LEN)
                .min(avail);
            let start = played - span as u64;
            for c in 0..cols {
                let s0 = (c * span) / cols;
                let s1 = (((c + 1) * span) / cols).max(s0 + 1).min(span);
                let mut pl = 0i32;
                let mut pr = 0i32;
                for k in s0..s1 {
                    let idx = ((start + k as u64) as usize) & WAVE_RING_MASK;
                    pl = pl.max(i32::from(self.ring_l[idx]).abs());
                    pr = pr.max(i32::from(self.ring_r[idx]).abs());
                }
                out_l[c] = (pl as f32 / 32768.0).clamp(0.0, 1.0);
                out_r[c] = (pr as f32 / 32768.0).clamp(0.0, 1.0);
            }

            (m.peak_l, m.peak_r)
        }

        /// Compute real-time Hann-windowed log-frequency spectrum bars `[0.0, 1.0]` ending at `played`.
        pub fn snapshot_spectrum(&self, played: u64, out_bars: &mut [f32]) -> (f32, f32) {
            let avail = played.min(WAVE_RING_LEN as u64) as usize;
            if avail < 8 || out_bars.is_empty() {
                out_bars.fill(0.0);
                return (0.0, 0.0);
            }

            let m = self.snapshot_meters(played);
            let mut mono = [0.0f32; FFT_LEN];
            let take = avail.min(FFT_LEN);
            let start = played - take as u64;
            let offset = FFT_LEN - take;
            for k in 0..take {
                let idx = ((start + k as u64) as usize) & WAVE_RING_MASK;
                let v = (i32::from(self.ring_l[idx]) + i32::from(self.ring_r[idx])) as f32;
                mono[offset + k] = v / 65536.0;
            }
            compute_spectrum_bars(&mono, self.sample_rate, out_bars);
            (m.peak_l, m.peak_r)
        }
    }

    impl Drop for AudioOut {
        fn drop(&mut self) {
            self.flush();
            // SAFETY: All headers have been reset and unprepared; safe to close handle once.
            unsafe {
                waveOutClose(self.hwo);
            }
        }
    }

    #[cfg(test)]
    mod winmm_tests {
        use super::*;

        #[test]
        fn winmm_abi_sizes() {
            assert_eq!(size_of::<WaveFormatEx>(), 18);
            assert_eq!(size_of::<WaveHdr>(), 48);
            assert_eq!(size_of::<MmTime>(), 12);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::MeterSnapshot;

    /// Non-Windows stub: CLI decode modes (`--info`, `-s/--stdout`, `-w/--wav`, stdin `-`) work
    /// cross-platform; live speaker output currently uses Windows WinMM.
    pub struct AudioOut;

    impl AudioOut {
        pub fn open(_sample_rate: u32, _channels: u8) -> Result<Self, String> {
            Err(
                "live audio playback is currently supported on Windows (use --info, -w/--wav, or -s/--stdout on this platform)"
                    .to_string(),
            )
        }

        pub fn chunk_samples(&self) -> usize {
            1152
        }

        pub fn sample_rate(&self) -> u32 {
            44_100
        }

        pub fn channels(&self) -> u16 {
            2
        }

        pub fn is_paused(&self) -> bool {
            false
        }

        pub fn next_free_slot(&mut self) -> Option<usize> {
            None
        }

        pub fn has_in_flight(&mut self) -> bool {
            false
        }

        pub fn submit(
            &mut self,
            _slot_idx: usize,
            _pcm: &[i16],
            _samples_per_ch: usize,
            _volume_pct: u8,
            _muted: bool,
        ) -> Result<(), String> {
            Err("live audio playback is unsupported on this platform".to_string())
        }

        pub fn set_paused(&mut self, _pause: bool) {}

        pub fn flush(&mut self) {}

        pub fn played_since_reset(&mut self) -> u64 {
            0
        }

        pub fn snapshot_meters(&self, _played: u64) -> MeterSnapshot {
            MeterSnapshot::default()
        }

        pub fn snapshot_scope(&self, _played: u64, out_mono: &mut [f32]) -> (f32, f32) {
            out_mono.fill(0.0);
            (0.0, 0.0)
        }

        pub fn snapshot_stereo_scope(
            &self,
            _played: u64,
            out_l: &mut [f32],
            out_r: &mut [f32],
        ) -> (f32, f32) {
            out_l.fill(0.0);
            out_r.fill(0.0);
            (0.0, 0.0)
        }

        pub fn snapshot_envelope(&self, _played: u64, out_env: &mut [f32]) -> (f32, f32) {
            out_env.fill(0.0);
            (0.0, 0.0)
        }

        pub fn snapshot_stereo_envelope(
            &self,
            _played: u64,
            out_l: &mut [f32],
            out_r: &mut [f32],
        ) -> (f32, f32) {
            out_l.fill(0.0);
            out_r.fill(0.0);
            (0.0, 0.0)
        }

        pub fn snapshot_spectrum(&self, _played: u64, out_bars: &mut [f32]) -> (f32, f32) {
            out_bars.fill(0.0);
            (0.0, 0.0)
        }
    }

    impl Drop for AudioOut {
        fn drop(&mut self) {}
    }
}

pub use platform::AudioOut;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_detects_1khz_sine_peak() {
        let sr = 44_100u32;
        let mut sig = [0.0f32; FFT_LEN];
        for (i, dst) in sig.iter_mut().enumerate() {
            *dst = (2.0 * PI * 1000.0 * (i as f32) / (sr as f32)).sin();
        }
        let mut bars = [0.0f32; 24];
        compute_spectrum_bars(&sig, sr, &mut bars);
        let (max_idx, &max_val) = bars
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        // 1000 Hz on log scale 50..16000 Hz sits at log(20)/log(320) = 0.519 -> bar ~12.
        assert!(
            (11..=13).contains(&max_idx),
            "1 kHz peak landed at bar {max_idx}: {bars:?}"
        );
        assert!(max_val > 0.90, "expected ~0 dBFS bar (>0.90), got {max_val}");
        assert!(
            bars[0] < 0.15 && bars[23] < 0.15,
            "expected low sidelobes: {bars:?}"
        );
    }
}
