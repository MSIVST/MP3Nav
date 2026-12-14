//! Seeded generator of valid Layer I/II streams with exact expected subband samples (SPEC 4.3).
//! Self-contained (mp3nav_core and std only) so examples can include it by path.

use mp3nav_core::header::{Header, Layer, Mode, Version, parse_header};
use mp3nav_core::l12::tables::{layer1_quant, layer2_table};

#[derive(Clone, Copy)]
pub struct Spec {
    pub version: Version,
    pub layer: Layer,
    pub mode: Mode,
    pub mode_ext: u8,
    pub kbps: u32,
    pub rate: u32,
    pub protected: bool,
    pub frames: usize,
    pub seed: u64,
    /// Smallest scalefactor index drawn (largest is 62).
    pub min_scf: u8,
}

pub struct GenFrame {
    pub bytes: Vec<u8>,
    /// One entry per slot (12 for Layer I, 36 for Layer II): the exact sample of each channel and
    /// subband.
    pub subbands: Vec<[[f64; 32]; 2]>,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: u32) -> u32 {
        ((self.next() >> 11) % n as u64) as u32
    }
}

/// Bits, one per element, MSB first.
#[derive(Default)]
struct Bits(Vec<u8>);

impl Bits {
    fn put(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            self.0.push(((value >> i) & 1) as u8);
        }
    }
    fn bytes(&self) -> Vec<u8> {
        let mut v = vec![0u8; (self.0.len() + 7) / 8];
        for (i, &b) in self.0.iter().enumerate() {
            v[i / 8] |= b << (7 - i % 8);
        }
        v
    }
}

/// CRC-16 (polynomial 0x8005, initial 0xFFFF), one bit at a time.
fn crc_bits(bits: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in bits {
        let fb = (crc >> 15) as u8 ^ b;
        crc <<= 1;
        if fb != 0 {
            crc ^= 0x8005;
        }
    }
    crc
}

fn header(spec: &Spec) -> ([u8; 4], Header) {
    let v = match spec.version {
        Version::Mpeg1 => 3,
        Version::Mpeg2 => 2,
        Version::Mpeg25 => 0,
    };
    let l = match spec.layer {
        Layer::I => 3,
        Layer::II => 2,
        Layer::III => panic!("Layer III is not generated"),
    };
    let (mode, ext) = match spec.mode {
        Mode::Stereo => (0, 0),
        Mode::JointStereo => (1, spec.mode_ext),
        Mode::DualChannel => (2, 0),
        Mode::Mono => (3, 0),
    };
    let b1 = 0xE0 | v << 3 | l << 1 | u8::from(!spec.protected);
    let b3 = mode << 6 | ext << 4;
    for br in 1..=14u8 {
        for sr in 0..3u8 {
            let b = [0xFF, b1, br << 4 | sr << 2, b3];
            if let Ok(h) = parse_header(b) {
                if h.bitrate == spec.kbps * 1000 && h.sample_rate == spec.rate {
                    return (b, h);
                }
            }
        }
    }
    panic!("no header for {} kbit/s at {} Hz", spec.kbps, spec.rate);
}

/// Allocation fields and bit counts of one frame under construction.
struct Plan {
    layer1: bool,
    nch: usize,
    limit: usize,
    bound: usize,
    start: usize,
    h: Header,
}

impl Plan {
    fn coded(&self, sb: usize) -> usize {
        if sb < self.bound { self.nch } else { 1 }
    }
    fn nbal(&self, sb: usize) -> u32 {
        if self.layer1 {
            4
        } else {
            layer2_table(&self.h).nbal(sb)
        }
    }
    /// (levels, codeword bits, grouped) of allocation `a`, `None` when it has no samples.
    fn quant(&self, sb: usize, a: u32) -> Option<(u32, u32, bool)> {
        let q = if self.layer1 {
            layer1_quant(a)
        } else {
            layer2_table(&self.h).quant(sb, a)
        };
        q.map(|q| (q.levels, q.bits, q.grouped))
    }
    /// Bits the fields need, from the header to the last sample.
    fn total(&self, al: &[[u32; 32]; 2], sfi: &[[u32; 32]; 2]) -> usize {
        let mut bits = self.start;
        let mut granule = 0;
        for sb in 0..self.limit {
            for ch in 0..self.coded(sb) {
                bits += self.nbal(sb) as usize;
                if let Some((_, w, grouped)) = self.quant(sb, al[ch][sb]) {
                    granule += w as usize * if self.layer1 || grouped { 1 } else { 3 };
                }
            }
            for ch in 0..self.nch {
                if al[ch][sb] != 0 {
                    bits += if self.layer1 {
                        6
                    } else {
                        2 + 6 * [3, 2, 1, 2][sfi[ch][sb] as usize]
                    };
                }
            }
        }
        bits + 12 * granule
    }
}

pub fn generate(spec: &Spec) -> Vec<GenFrame> {
    let mut rng = Rng(if spec.seed == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        spec.seed
    });
    let (hb, h) = header(spec);
    let layer1 = spec.layer == Layer::I;
    let nch = h.channels();
    let limit = if layer1 { 32 } else { layer2_table(&h).sblimit };
    let bound = if h.mode == Mode::JointStereo {
        (4 * (h.mode_extension as usize + 1)).min(limit)
    } else {
        limit
    };
    let plan = Plan {
        layer1,
        nch,
        limit,
        bound,
        start: if h.protected { 48 } else { 32 },
        h,
    };
    let slots = if layer1 { 12 } else { 36 };
    let mut out = Vec::new();

    for _ in 0..spec.frames {
        // Draw allocations (shared above the bound), scfsi, scalefactors and codes up front.
        let mut al = [[0u32; 32]; 2];
        for sb in 0..limit {
            let n = if layer1 { 15 } else { 1 << plan.nbal(sb) };
            for ch in 0..plan.coded(sb) {
                al[ch][sb] = rng.below(n);
            }
            if sb >= bound && nch == 2 {
                al[1][sb] = al[0][sb];
            }
        }
        let mut sfi = [[0u32; 32]; 2];
        let mut scf = [[[0u32; 3]; 32]; 2];
        for sb in 0..limit {
            for ch in 0..nch {
                if !layer1 {
                    sfi[ch][sb] = rng.below(4);
                }
                for part in 0..3 {
                    scf[ch][sb][part] = spec.min_scf as u32 + rng.below(63 - spec.min_scf as u32);
                }
                // Parts that share a transmitted value.
                let s = &mut scf[ch][sb];
                match sfi[ch][sb] {
                    1 => s[1] = s[0],
                    2 => {
                        s[1] = s[0];
                        s[2] = s[0];
                    }
                    3 => s[2] = s[1],
                    _ => {}
                }
            }
        }
        // Codes: [slot][ch][sb]; shared above the bound.
        let mut code = vec![[[0u32; 32]; 2]; slots];
        for g in 0..12 {
            for sb in 0..limit {
                for ch in 0..plan.coded(sb) {
                    let Some((levels, _, _)) = plan.quant(sb, al[ch][sb]) else {
                        continue;
                    };
                    for k in 0..if layer1 { 1 } else { 3 } {
                        code[g * if layer1 { 1 } else { 3 } + k][ch][sb] = rng.below(levels);
                    }
                }
            }
        }

        // Zero the highest allocated subbands until the fields fit.
        while plan.total(&al, &sfi) > 8 * h.frame_len {
            let top = (0..limit)
                .rev()
                .find(|&sb| al[0][sb] != 0 || al[1][sb] != 0);
            let top = top.expect("the allocation fields alone exceed the frame");
            al[0][top] = 0;
            al[1][top] = 0;
        }

        // Write.
        let mut b = Bits::default();
        for &x in &hb {
            b.put(x as u32, 8);
        }
        if h.protected {
            b.put(0, 16);
        }
        for sb in 0..limit {
            for ch in 0..plan.coded(sb) {
                b.put(al[ch][sb], plan.nbal(sb));
            }
        }
        if !layer1 {
            for sb in 0..limit {
                for ch in 0..nch {
                    if al[ch][sb] != 0 {
                        b.put(sfi[ch][sb], 2);
                    }
                }
            }
        }
        let cov_end = b.0.len();
        for sb in 0..limit {
            for ch in 0..nch {
                if al[ch][sb] == 0 {
                    continue;
                }
                let s = scf[ch][sb];
                let sent: Vec<u32> = match (layer1, sfi[ch][sb]) {
                    (true, _) | (_, 2) => vec![s[0]],
                    (_, 0) => s.to_vec(),
                    (_, 1) => vec![s[0], s[2]],
                    _ => vec![s[0], s[1]],
                };
                for v in sent {
                    b.put(v, 6);
                }
            }
        }
        for g in 0..12 {
            for sb in 0..limit {
                for ch in 0..plan.coded(sb) {
                    let Some((levels, w, grouped)) = plan.quant(sb, al[ch][sb]) else {
                        continue;
                    };
                    if layer1 {
                        b.put(code[g][ch][sb], w);
                    } else if grouped {
                        let c = &code[g * 3..g * 3 + 3];
                        b.put(
                            c[0][ch][sb] + levels * c[1][ch][sb] + levels * levels * c[2][ch][sb],
                            w,
                        );
                    } else {
                        for k in 0..3 {
                            b.put(code[g * 3 + k][ch][sb], w);
                        }
                    }
                }
            }
        }
        assert!(b.0.len() <= 8 * h.frame_len);
        b.0.resize(8 * h.frame_len, 0);
        if h.protected {
            let mut covered = b.0[16..32].to_vec();
            covered.extend_from_slice(&b.0[48..cov_end]);
            let crc = crc_bits(&covered);
            for i in 0..16 {
                b.0[32 + i] = ((crc >> (15 - i)) & 1) as u8;
            }
        }

        // Expected samples, closed form of SPEC 4.3.
        let mut subbands = vec![[[0.0f64; 32]; 2]; slots];
        for slot in 0..slots {
            let g = if layer1 { slot } else { slot / 3 };
            let part = if layer1 { 0 } else { g / 4 };
            for sb in 0..limit {
                for ch in 0..nch {
                    let c = if sb < bound { ch } else { 0 };
                    let Some((levels, _, _)) = plan.quant(sb, al[c][sb]) else {
                        continue;
                    };
                    let l = levels as f64;
                    let v = code[slot][c][sb] as f64;
                    let i = scf[ch][sb][part] as f64;
                    subbands[slot][ch][sb] =
                        (2.0 * v - (l - 1.0)) / l * (2.0f64).powf(1.0 - i / 3.0);
                }
            }
        }
        out.push(GenFrame {
            bytes: b.bytes(),
            subbands,
        });
    }
    out
}

pub fn stream(frames: &[GenFrame]) -> Vec<u8> {
    frames
        .iter()
        .flat_map(|f| f.bytes.iter().copied())
        .collect()
}

/// The `gen_l12` streams, `(name, spec)`. Each name spells its spec,
/// `l{1,2}_m{1,2,25}_{rate}k_{mode}_{kbit/s}[_crc][_loud]`: 40 frames, protected when `_crc`,
/// `min_scf` 12 (0 when `_loud`), and the seed the 64-bit FNV-1a hash of the name.
pub fn gen_l12_streams() -> Vec<(&'static str, Spec)> {
    const NAMES: [&str; 29] = [
        "l1_m1_44k_stereo_384",
        "l1_m1_44k_joint0_256",
        "l1_m1_44k_joint1_256",
        "l1_m1_44k_joint2_256",
        "l1_m1_44k_joint3_256",
        "l1_m1_44k_dual_320",
        "l1_m1_44k_mono_192_crc",
        "l1_m1_48k_stereo_448",
        "l1_m1_32k_mono_32",
        "l1_m2_22k_stereo_256_crc",
        "l1_m2_16k_mono_32",
        "l1_m25_8k_stereo_64",
        "l1_m25_11k_mono_128",
        "l2_m1_44k_stereo_128",
        "l2_m1_44k_joint0_192_crc",
        "l2_m1_44k_joint1_192_crc",
        "l2_m1_44k_joint2_192_crc",
        "l2_m1_44k_joint3_192_crc",
        "l2_m1_44k_dual_384",
        "l2_m1_44k_stereo_192_loud",
        "l2_m1_48k_stereo_192",
        "l2_m1_48k_stereo_64",
        "l2_m1_48k_joint3_64",
        "l2_m1_32k_stereo_96",
        "l2_m1_32k_mono_32",
        "l2_m2_24k_stereo_160_crc",
        "l2_m2_16k_mono_8",
        "l2_m25_12k_stereo_64",
        "l2_m25_8k_mono_32",
    ];
    NAMES.iter().map(|&name| (name, spec_of(name))).collect()
}

fn spec_of(name: &str) -> Spec {
    let f: Vec<&str> = name.split('_').collect();
    let layer = match f[0] {
        "l1" => Layer::I,
        "l2" => Layer::II,
        _ => panic!("{name}: layer"),
    };
    let version = match f[1] {
        "m1" => Version::Mpeg1,
        "m2" => Version::Mpeg2,
        "m25" => Version::Mpeg25,
        _ => panic!("{name}: version"),
    };
    let rate = match f[2] {
        "44k" => 44_100,
        "22k" => 22_050,
        "11k" => 11_025,
        k => {
            1000 * k
                .strip_suffix('k')
                .and_then(|k| k.parse::<u32>().ok())
                .expect(name)
        }
    };
    let (mode, mode_ext) = match f[3] {
        "stereo" => (Mode::Stereo, 0),
        "dual" => (Mode::DualChannel, 0),
        "mono" => (Mode::Mono, 0),
        j => {
            let ext = j.strip_prefix("joint").and_then(|e| e.parse().ok());
            (Mode::JointStereo, ext.expect(name))
        }
    };
    let seed = name.bytes().fold(0xCBF2_9CE4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3)
    });
    Spec {
        version,
        layer,
        mode,
        mode_ext,
        kbps: f[4].parse().expect(name),
        rate,
        protected: f[5..].contains(&"crc"),
        frames: 40,
        seed,
        min_scf: if f[5..].contains(&"loud") { 0 } else { 12 },
    }
}
