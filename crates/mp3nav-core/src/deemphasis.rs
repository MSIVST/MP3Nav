//! MPEG audio de-emphasis filters (ISO/IEC 11172-3 2.4.2.3: 50/15 us and CCITT J.17).
//!
//! Pure integer Q30 first-order IIR filters derived by matched-z pole-zero mapping from the
//! standard analog transfer functions:
//! - 50/15 us (IEC 60908): `H(s) = (1 + s * 15 us) / (1 + s * 50 us)`, DC gain = 1.
//! - CCITT J.17 (ITU-T Rec. J.17): `H(s) = (1 + s / (3000 * sqrt(75))) / (1 + s / 3000)`,
//!   normalised to DC gain = 1 (`|H(w)| <= 1` at every frequency, no clipping).
//!
//! State is kept in Q15 (`i16 << 15`, 15 fractional bits) per channel so recursive rounding
//! stays well below 1 LSB. All-zero state equals `DeemphasisMode::Auto` with cleared history.

/// De-emphasis filter mode for `Decoder` and `Stream`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeemphasisMode {
    /// Follow the frame header's emphasis bits (`1` = 50/15 us, `3` = CCITT J.17; `0` = none
    /// and `2` = reserved do nothing, at zero filtering cost on normal files).
    #[default]
    Auto = 0,
    /// Never apply de-emphasis, ignoring the frame header bits.
    Off = 1,
    /// Always apply 50/15 us de-emphasis regardless of the frame header bits.
    Force5015 = 2,
    /// Always apply CCITT J.17 de-emphasis regardless of the frame header bits.
    ForceJ17 = 3,
}

impl DeemphasisMode {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Auto),
            1 => Some(Self::Off),
            2 => Some(Self::Force5015),
            3 => Some(Self::ForceJ17),
            _ => None,
        }
    }
}

/// First-order IIR coefficients `[b0, b1, a1]` in Q30 (`1 << 30`), with `b0 + b1 + a1 == 1 << 30`
/// (exact unit DC gain) for `y[n] = b0 * x[n] + b1 * x[n-1] + a1 * y[n-1]`.
///
/// Order matches the nine MPEG-1/2/2.5 sample rates:
/// 44100, 48000, 32000, 22050, 24000, 16000, 11025, 12000, 8000 Hz.
const COEFF_5015: [[i32; 3]; 9] = [
    [502_259_973, -110_764_028, 682_245_879], // 44100 Hz
    [487_429_113, -121_541_526, 707_854_237], // 48000 Hz
    [569_979_999, -70_970_758, 574_732_583],  // 32000 Hz
    [672_978_608, -32_729_668, 433_492_884],  // 22050 Hz
    [647_345_227, -40_249_676, 466_646_273],  // 24000 Hz
    [778_174_342, -12_064_701, 307_632_183],  // 16000 Hz
    [900_862_118, -2_130_782, 175_010_488],   // 11025 Hz
    [874_318_234, -3_380_044, 202_803_634],   // 12000 Hz
    [985_840_694, -236_966, 88_138_096],      //  8000 Hz
];

const COEFF_J17: [[i32; 3]; 9] = [
    [158_616_050, -88_001_475, 1_003_127_249], // 44100 Hz
    [155_637_429, -90_582_701, 1_008_687_096], // 48000 Hz
    [172_825_928, -76_737_160, 977_653_056],   // 32000 Hz
    [197_323_849, -60_738_662, 937_156_637],   // 22050 Hz
    [190_798_456, -64_630_466, 947_573_834],   // 24000 Hz
    [228_658_231, -45_079_645, 890_163_238],   // 16000 Hz
    [282_568_996, -26_772_923, 817_945_751],   // 11025 Hz
    [268_295_824, -30_784_973, 836_230_973],   // 12000 Hz
    [349_348_921, -13_578_341, 737_971_244],   //  8000 Hz
];

#[optimize(size)]
fn rate_index(sample_rate: u32) -> usize {
    match sample_rate {
        44_100 => 0,
        48_000 => 1,
        32_000 => 2,
        22_050 => 3,
        24_000 => 4,
        16_000 => 5,
        11_025 => 6,
        12_000 => 7,
        8_000 => 8,
        _ => 0,
    }
}

/// Per-stream de-emphasis configuration and filter history. All-zero is `Auto` with cleared state.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Deemph {
    mode: u8,
    /// Last active curve (`0` = inactive, `1` = 50/15 us, `3` = CCITT J.17).
    active: u8,
    _pad: [u8; 2],
    /// Previous input sample per channel, in Q15 (`i16 << 15`).
    x1: [i32; 2],
    /// Previous output sample per channel, in Q15.
    y1: [i32; 2],
}

impl Deemph {
    pub fn set_mode(&mut self, mode: DeemphasisMode) {
        self.mode = mode as u8;
    }

    pub fn mode(&self) -> DeemphasisMode {
        DeemphasisMode::from_u8(self.mode).unwrap_or(DeemphasisMode::Auto)
    }

    /// Clears filter history while keeping the configured mode.
    #[optimize(size)]
    pub fn reset_state(&mut self) {
        self.active = 0;
        self.x1 = [0; 2];
        self.y1 = [0; 2];
    }

    /// Applies de-emphasis in place to `samples` interleaved frames (`samples * channels` shorts).
    /// Zero-cost single branch when inactive (normal `emphasis == 0` streams in `Auto`, or `Off`).
    #[inline(always)]
    pub fn process(
        &mut self,
        header_emphasis: u8,
        sample_rate: u32,
        channels: usize,
        pcm: &mut [i16],
        samples: usize,
    ) {
        let eff = match self.mode {
            1 => 0,
            2 => 1,
            3 => 3,
            _ => match header_emphasis {
                1 | 3 => header_emphasis,
                _ => 0,
            },
        };
        if eff == 0 {
            if self.active != 0 {
                self.reset_state();
            }
            return;
        }
        self.apply(eff, sample_rate, channels, pcm, samples);
    }

    #[inline(never)]
    #[optimize(size)]
    fn apply(
        &mut self,
        eff: u8,
        sample_rate: u32,
        channels: usize,
        pcm: &mut [i16],
        samples: usize,
    ) {
        if self.active != eff {
            self.x1 = [0; 2];
            self.y1 = [0; 2];
            self.active = eff;
        }
        let nch = channels.min(2);
        if nch == 0 {
            return;
        }
        if nch == 1 {
            self.x1[1] = 0;
            self.y1[1] = 0;
        }
        let idx = rate_index(sample_rate);
        let coeffs = if eff == 3 {
            COEFF_J17.get(idx).copied().unwrap_or(COEFF_J17[0])
        } else {
            COEFF_5015.get(idx).copied().unwrap_or(COEFF_5015[0])
        };
        let (b0, b1, a1) = (
            i64::from(coeffs[0]),
            i64::from(coeffs[1]),
            i64::from(coeffs[2]),
        );
        const Q15_MIN: i64 = -(32_768 << 15);
        const Q15_MAX: i64 = 32_767 << 15;
        let (mut x1, mut y1) = (self.x1, self.y1);
        for frame in pcm.chunks_exact_mut(nch).take(samples) {
            for (ch, s) in frame.iter_mut().enumerate() {
                if let (Some(px), Some(py)) = (x1.get_mut(ch), y1.get_mut(ch)) {
                    let x = i32::from(*s) << 15;
                    let acc = b0 * i64::from(x) + b1 * i64::from(*px) + a1 * i64::from(*py);
                    let y = ((acc + (1i64 << 29)) >> 30).clamp(Q15_MIN, Q15_MAX) as i32;
                    *px = x;
                    *py = y;
                    *s = ((y + (1 << 14)) >> 15).clamp(-32_768, 32_767) as i16;
                }
            }
        }
        (self.x1, self.y1) = (x1, y1);
    }
}
