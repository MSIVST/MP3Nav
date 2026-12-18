# MP3Nav-RS specification

Version 0.8, 2026-12-18. Status: approved targets; plan 1 complete (branch `plan1-layer3-frame-decoder`);
plan 2 complete (branch `plan2-layers-1-2`, stacked on plan 1); plan 3 complete (branch
`plan3-stream-api`, stacked on plan 2); plan 4 complete (branch `plan4-hardening`, stacked on plan 3):
the 24 h fuzz campaign (4 workers per target) found nothing, and the ARM replay passes on the
final corpus.
0.2 adds the top-band intensity rule (§4.2), zero bytes between frames (§7) and plan 3's stream cases (§9).
0.3 specifies Layers I and II (§4.1 CRC, §4.3, §5, §7) for plan 2.
0.4: scalefactor index 63 decodes by the formula instead of making the frame `BAD` (§4.3, §5, §7).
0.5 specifies the stream API (§6.1, §7, §8, §9) for plan 3.
0.6 specifies hardening (§6, §6.1 Limits, §7, §8, §9) for plan 4.
0.7 records plan 4 complete (see Status).
0.8: the first-frame search limit is 131,072 bytes, and a VBRI tag frame is a tag frame (§6.1 Open
steps 3 and 4), from the HydrogenAudio decoder test pack.

MP3Nav-RS is a clean-room Rust MPEG audio decoder that replaces MP3Nav (hardened Rockbox libMAD, GPL)
in bare-metal ARM1176 firmware. It has the same C interface, a permissive licence, and measured
targets for precision, speed and memory.

## 1. Targets
All numbers are measured in emulation on ARM1176 (Unicorn, CPU model ARM1176), with the benchmark
method of `C:\.Claude_Garmin\analysis\mp3_decoder_bench_20261202` (instruction counts, not cycles).
The reference column gives the decoder that sets each target.

| # | Target | Final gate | Interim gate, plan 1 | Reference |
|---|---|---|---|---|
| T1 | RMS error vs FFmpeg float, every valid file | ≤ 0.31 LSB | same | minimp3: 0.289 |
| T2 | Worst single-sample error, every valid file | ≤ 2 LSB | same | minimp3: 2 |
| T3 | M instructions per audio second, 128 kbit/s stereo music | ≤ 11.9 | ≤ 23.8 | Helix: 11.9 |
| T4 | M instructions per audio second, 320 kbit/s stereo music | ≤ 14.1 | ≤ 28.2 | Helix: 14.1 |
| T5 | Worst single frame, any Layer III file (M instr/s) | ≤ 16.9 | ≤ 33.8 | Helix: 16.9 |
| T6 | Decoder state, one stream | ≤ 24,576 B | same | Helix: 23,820 |
| T7 | Peak stack during decode | ≤ 1,024 B | ≤ 2,048 B | Helix: 468 |
| T8 | Code + tables, size-optimised build | ≤ 40,960 B | reported | Helix: 34,838 |
| T9 | Formats | MPEG-1, 2, 2.5; Layers I, II, III; mono, stereo, joint (MS, intensity), dual channel | Layer III | MP3Nav |
| T10 | Damaged input | §7, every case | §7 for Layer III | MP3Nav |

LSB means one step of the 16-bit output. 0.289 LSB RMS is the floor that rounding a perfect decoder
to 16 bits gives.

## 2. Clean-room rules
1. **Allowed sources:**
   - ISO/IEC 11172-3:1993 and ISO/IEC 13818-3:1998: their syntax, semantics, formulas and tables,
     as the implementer knows them.
   - **PDMP3** (Unlicense, public domain), `technosaurus/PDMP3` @ `2a206a3ada78ec4d13434847f05f50097c60c36a`,
     `pdmp3.c` SHA-256 `3fa7df3b90d47696e656cb0d277296f19048832432c4b2a0584b64c71bfc1ff7`.
   - **minimp3** (CC0-1.0), `lieff/minimp3` @ `48e3a085f0e1a99446b34614e1e7f17f09dc2e82`.
   - Krister Lagerström's master's thesis on MP3 decoding.
   - This specification.
2. **Forbidden: do not open or copy** the source of:
   - libMAD in any form, including Rockbox's copy and `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\vendor`;
   - MP3Nav's `src/`;
   - Helix; PacketVideo/OpenCORE pvmp3; FFmpeg/libav; mpg123; LAME;
   - `C:\.Claude_MP3_Rockbox\mp3nav-rs-probe`, which was written by someone who read libMAD;
   - the scratch folders holding those sources.
3. **Allowed as black boxes:** running FFmpeg, MP3Nav or any decoder binary and comparing outputs.
   Reading MP3Nav's test fixtures (MP3 files) and its fixture manifests.
4. **`PROVENANCE.md`:** one line for every table (source, pinned version, the script that extracted or
   computed it) and for every algorithm (the ISO clause or published method).
5. **Who writes what:** the author of this spec has read libMAD. They supply requirements, interfaces
   and tests, never decoder code. The decoder code is written by implementers who follow rules 1–4.

## 3. Platform and code rules
- **Crates:** a Cargo workspace with two crates.
  - `crates/mp3nav-core`: `#![no_std]` rlib, `#![forbid(unsafe_code)]`, no dependencies.
  - `crates/mp3nav-ffi`: staticlib with the C ABI and the panic handler; the only `unsafe` code.
- **Edition:** Rust 2024.
- **Host tests:** `cargo test` on the stable toolchain (std allowed in tests and examples).
- **ARM build:** `cargo +nightly build -p mp3nav-ffi --release --target armv6-none-eabi -Z build-std=core`,
  with `-C target-cpu=arm1176jzf-s`. The target spec sets soft-float and `+strict-align`.
- **No floating point** in `mp3nav-core` library code: no `f32`/`f64`. Floating point is allowed in tests,
  examples and table generators.
- **Memory:** no heap and no mutable statics. All state lives in one `#[repr(C)]` `Decoder` in
  caller-provided memory.
  - An all-zero `Decoder` must be a valid freshly reset decoder. The FFI zeroes the memory and uses it
    in place, and never builds a `Decoder` on the stack.
  - No local array larger than 256 bytes. Working buffers live in `Decoder`.
- **No panics:** the staticlib's panic handler calls the undefined symbol
  `mp3nav_rs_panic_is_reachable`, so every ARM link proves that no panic path is left.
- **Thumb interworking:** callable from Thumb and ARM code (the linker adds the veneers).
- **Alignment:** no unaligned halfword or word accesses (checked by hooking every access in
  emulation).
- **Formats:** spectral and subband samples are `i32` with 26 fractional bits (Q26); PCM is `i16`.
  Fixed-point formats inside a stage are the implementer's choice, if that stage meets §5's
  precision bounds.

## 4. Decoding: normative references
Each item names the clause that governs it. Values the tests rely on are given here.

### 4.1 Frame header (11172-3 2.4.1.3, 2.4.2.3; 13818-3 LSF; MPEG-2.5 extension)
- **Sync and version:** an 11-bit sync of all ones. Version bits `11` = MPEG-1, `10` = MPEG-2,
  `00` = MPEG-2.5, `01` = reserved (reject).
- **Layer bits:** `01` = III, `10` = II, `11` = I, `00` = reserved (reject).
- **Bitrate index:** 0 = free format (unsupported: reject), 15 = invalid (reject).
- **Sample-rate index:** 3 is reserved (reject).
- **Bitrates (kbit/s), index 1–14:**
  - MPEG-1 L1: 32 64 96 128 160 192 224 256 288 320 352 384 416 448
  - MPEG-1 L2: 32 48 56 64 80 96 112 128 160 192 224 256 320 384
  - MPEG-1 L3: 32 40 48 56 64 80 96 112 128 160 192 224 256 320
  - MPEG-2/2.5 L1: 32 48 56 64 80 96 112 128 144 160 176 192 224 256
  - MPEG-2/2.5 L2, L3: 8 16 24 32 40 48 56 64 80 96 112 128 144 160
- **Sample rates (Hz):** MPEG-1 44100 48000 32000; MPEG-2 22050 24000 16000; MPEG-2.5 11025 12000 8000.
- **Frame length in bytes** (bitrate b in bit/s, sample rate f, padding p):
  - Layer I: (12·b/f + p)·4
  - Layer II, and Layer III MPEG-1: 144·b/f + p
  - Layer III MPEG-2/2.5: 72·b/f + p

  The divisions truncate.
- **Samples per frame:** Layer I 384; Layer II 1152; Layer III 1152 (MPEG-1) or 576 (MPEG-2/2.5).
- **CRC:** when protection_bit = 0, a 16-bit CRC follows the header.
  - Polynomial 0x8005, initial value 0xFFFF.
  - It covers header bytes 2–3 and then the side information (Layer III), the allocation bits
    (Layer I), or the allocation and `scfsi` bits (Layer II).
  - A mismatch is reported in `FrameInfo` and does not stop decoding.

### 4.2 Layer III (11172-3 2.4.1.7, 2.4.2.7, 2.4.3.4, Annex A; 13818-3 2.4.3.2 and the LSF changes)
- **Side information:**
  - 17 bytes (MPEG-1 mono) or 32 (MPEG-1 stereo); 9 or 17 for MPEG-2/2.5.
  - `main_data_begin` has 9 bits (MPEG-1) or 8 bits (LSF).
  - LSF side information has no `preflag` bit; it comes from `scalefac_compress`.
- **Reservoir:**
  - Main data of a frame starts `main_data_begin` bytes before the first main-data byte of this frame,
    in the main-data stream of the preceding frames.
  - The reservoir holds at least 511 bytes of history plus one frame's main data.
  - If it holds fewer than `main_data_begin` bytes, the frame is reservoir-starved (§6, §7).
- **Granules and lines:** 2 granules (MPEG-1) or 1 (LSF), each of 576 frequency lines per channel.
- **Scalefactors:**
  - MPEG-1: with `scfsi` band groups 0–5, 6–10, 11–15, 16–20, and slen pairs for
    `scalefac_compress` 0–15:
    - slen1 = 0 0 0 0 3 1 1 1 2 2 2 3 3 3 4 4
    - slen2 = 0 1 2 3 0 1 2 3 1 2 3 1 2 3 2 3
  - LSF: the 13818-3 partitions, including the intensity-stereo right-channel variant.
  - `pretab` (long sfb 0–20) = 0 0 0 0 0 0 0 0 0 0 0 1 1 1 1 2 2 3 3 3 2.
- **Huffman decoding:**
  - Tables 0–31, with linbits, from 11172-3 Annex B.
  - Count1 tables A and B.
  - Regions come from `region0_count`/`region1_count` and the scalefactor band table, with the
    implied values when `window_switching_flag` = 1.
  - Decoding never reads past the end of `part2_3_length`. Lines it does not reach are 0.
- **Requantisation:**
  - Long blocks: xr = sign(is)·|is|^(4/3) · 2^((global_gain − 210)/4) · 2^(−m·(scalefac_l + preflag·pretab)).
  - Short blocks: xr = sign(is)·|is|^(4/3) · 2^((global_gain − 210 − 8·subblock_gain[w])/4) · 2^(−m·scalefac_s[w]).
  - m = 0.5 if `scalefac_scale` = 0, else 1. |is| ≤ 8206 (15 + 2^13 − 1).
- **Stereo:**
  - MS: L = (M + S)/√2, R = (M − S)/√2.
  - MPEG-1 intensity: is_pos 0–6, ratio t = tan(is_pos·π/12), L = x·t/(1 + t), R = x/(1 + t);
    is_pos 7 is illegal, so the band is not intensity-coded.
  - LSF intensity: io = 2^(−1/4) if intensity_scale = 0, else 2^(−1/2).
    - is_pos = 0: kL = kR = 1.
    - Odd is_pos: kL = io^((is_pos + 1)/2), kR = 1.
    - Even is_pos > 0: kL = 1, kR = io^(is_pos/2).
    - Then L = x·kL, R = x·kR.
    - The maximum value of a partition's slen is the illegal position.
  - Intensity starts above the last non-zero line of the right channel, per the clause.
  - **Top band** (long sfb 21; short sfb 12 of each window), which has no transmitted scalefactor:
    it takes the intensity position and the illegal value of the band below (long sfb 20; short
    sfb 11 of the same window). A band below the intensity bound counts as having the illegal
    position. So if the band below is not intensity-coded, the top band is not either: it gets MS
    if MS is on, else nothing, even when the top band itself lies above the bound. (Ledger R10, R10a.)
- **Reorder:** short-block lines are reordered as the clause describes; the long part of a mixed block
  is not reordered.
- **Alias reduction:**
  - Between adjacent subbands of long blocks; for mixed blocks, only between the subbands of the long
    part: 0 and 1 (0–1, 1–2 and 2–3 at MPEG-2.5 8 kHz, where the long part is 4 subbands; ledger R18).
  - Coefficients cs_i = 1/√(1 + c_i²), ca_i = c_i/√(1 + c_i²), with
    c = −0.6, −0.535, −0.33, −0.185, −0.095, −0.041, −0.0142, −0.0037.
- **IMDCT:**
  - x_i = Σ_{k=0}^{n/2−1} X_k·cos(π/(2n)·(2i + 1 + n/2)·(2k + 1)), i = 0…n−1.
    n = 36 for long blocks, 12 for each of the 3 short windows.
  - Windows by block type: 0 normal, 1 start, 2 short, 3 stop, as in the clause.
  - The first 18 outputs are added to the previous granule's last 18, which are then kept.
- **Frequency inversion:** in odd subbands, odd time samples are negated.
- **Synthesis (Annex A.2):**
  - V_i = Σ_k cos((16 + i)(2k + 1)π/64)·S_k, i = 0…63, then the 512-tap window D (Table B.3)
    over the last 16 V vectors.
  - Must use a fast DCT-32 (O(n log n)), not the 64×32 matrix.

### 4.3 Layers I and II (11172-3 2.4.1.5–6, 2.4.2.5–6, 2.4.3.2–3, Annex B; 13818-3 Table B.1): plan 2
- **Channels and bound:** 2 channels unless mono. In joint stereo, `bound` = 4·(mode_extension + 1)
  subbands; otherwise 32. Below the bound each channel has its own allocation and samples. From the
  bound up, one allocation and one sample stream serve both channels, and each channel keeps its own
  `scfsi` and scalefactors. Dual channel decodes as stereo.
- **Layer I** (384 samples: 12 per subband):
  - Order: allocation (4 bits per subband: channel 0, then 1, below the bound; one above), then a
    6-bit scalefactor index for each allocated subband and channel (subband outer, channel inner),
    then 12 rounds of one sample per allocated subband (subband outer, channel inner; one shared
    sample above the bound).
  - Allocation a = 0: no samples. 1–14: samples of a + 1 bits, L = 2^(a+1) − 1 levels. 15 is
    forbidden (§7).
- **Layer II** (1152 samples: 12 granules of 3 per subband):
  - **Table:** gives the subbands used (`sblimit`), the allocation bits per subband (`nbal`) and the
    quantiser of each allocation index. MPEG-1 picks by b = bitrate ÷ channels in kbit/s and the
    sample rate: b < 56: B.2d at 32 kHz, B.2c otherwise; b ≥ 96 and not 48 kHz: B.2b; otherwise B.2a.
    MPEG-2 and MPEG-2.5: 13818-3 Table B.1. Bitrate and mode combinations that 11172-3 does not
    allow are decoded by the same rule. The bound is at most `sblimit`.
  - **Rows** (quantiser levels for allocation index 1, 2, …; index 0 = no samples; `nbal` bits):
    - A (4): 3 7 15 31 63 127 255 511 1023 2047 4095 8191 16383 32767 65535
    - B (4): 3 5 7 9 15 31 63 127 255 511 1023 2047 4095 8191 65535
    - C (3): 3 5 7 9 15 31 65535
    - D (2): 3 5 65535
    - E (4): 3 5 9 15 31 63 127 255 511 1023 2047 4095 8191 16383 32767
    - F (3): 3 5 9 15 31 63 127
    - G (4): 3 5 7 9 15 31 63 127 255 511 1023 2047 4095 8191 16383
    - H (2): 3 5 9
  - **Tables** (rows for subbands 0, 1, …): B.2a (`sblimit` 27): A×3, B×8, C×12, D×4.
    B.2b (30): A×3, B×8, C×12, D×7. B.2c (8): E×2, F×6. B.2d (12): E×2, F×10.
    13818-3 B.1 (30): G×4, F×7, H×19.
  - **Codewords:** 3, 5 and 9 levels are grouped: one codeword of 5, 7 or 10 bits holds three
    samples, c = v0 + L·v1 + L²·v2, where v0 is the first sample. Every other quantiser has one
    codeword of log2(L + 1) bits per sample.
  - **Order:** allocation (`nbal` bits per subband below `sblimit`: channel 0, then 1, below the
    bound; one above); `scfsi` (2 bits per allocated subband and channel); scalefactor indices
    (6 bits each). `scfsi` 0 sends three, for parts 0, 1 and 2; 1 sends two, the first for parts 0
    and 1; 2 sends one for all three parts; 3 sends two, the second for parts 1 and 2. Then come
    12 granules, each with one codeword set per allocated subband (subband outer, channel inner;
    once above the bound). Granule g uses the scalefactor of part g ÷ 4.
- **Requantisation (both layers):** a code (or grouped digit) v of an L-level quantiser gives
  s'' = (2v − (L − 1)) / L, which equals 11172-3's C·(s''' + D). The sample is
  s''·2^(1 − i/3) for scalefactor index i = 0…63. 11172-3's table lists 0–62 only. Index 63 (2^−20)
  decodes by the same formula, because real encoders (libtwolame) send it in silent subbands and
  FFmpeg decodes it so (plan-2 ledger R9). Subbands without allocation, and those at or above
  `sblimit`, are 0.
- **Codes the standard leaves unused** decode by the same formula:
  - the all-ones ungrouped code (v = L, s'' = (L + 1)/L);
  - grouped codewords c ≥ L³, where v2 = c div L² may exceed L − 1.

  |s''| < 2 in every case.
- **MPEG-2.5:** Layer I and II frames decode as MPEG-2's (Layer II uses Table B.1).
- **Synthesis:** the subband samples go straight to §4.2's polyphase synthesis, with no frequency
  inversion. That is one slot per sample time: 12 slots per Layer I frame, 36 per Layer II frame.

### 4.4 Output
- 16-bit signed PCM, interleaved for stereo.
- Rounded to nearest (halves round up), saturated to −32768…32767.

## 5. Per-stage precision bounds (host tests against f64 models of §4)
- **Requantisation:** |error| ≤ 2^−22·max(1, |xr|) for every |is| ≤ 8206 and every gain/scalefactor
  combination whose |xr| ≤ 8.
- **Stereo, alias, IMDCT + window + overlap:** |error| ≤ 16 Q26 units per output sample.
- **Synthesis:** before rounding, RMS ≤ 0.02 LSB and max ≤ 0.1 LSB against f64 Annex A synthesis.
- **Layers I and II requantisation:** |error| ≤ 4 Q26 units, for every quantiser, every code it can
  carry (including the unused codes of §4.3) and every scalefactor index 0–63.
- **End to end:** T1 and T2.

## 6. C interface (frame API, compatible with MP3Nav's `mp3nav_frame.h`)
```c
typedef struct mp3nav_frame_dec mp3nav_frame_dec;
typedef struct { int channels; long rate; unsigned long bitrate; int layer; int version; } mp3nav_frame_info;
#define MP3NAV_FRAME_TRUNCATED (-1)  /* no whole frame in avail; *used = bytes before it */
#define MP3NAV_FRAME_BAD       (-2)  /* damaged, unsupported or reservoir-starved frame dropped */
#define MP3NAV_FRAME_SMALLBUF  (-3)  /* decoded, but capacity too small; dropped */
#define MP3NAV_FRAME_ARG       (-4)  /* bad argument */
size_t mp3nav_frame_memsize(void);
mp3nav_frame_dec *mp3nav_frame_init(void *mem, size_t memsize);   /* 0 if mem null, not 8-aligned or too small */
void mp3nav_frame_reset(mp3nav_frame_dec *d);                     /* drop reservoir and filter state */
int mp3nav_frame_decode(mp3nav_frame_dec *d, const unsigned char *in, size_t avail, size_t *used,
                        short *pcm, size_t capacity, mp3nav_frame_info *info);
int mp3nav_frame_decode_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                                mp3nav_frame_dec *d, const unsigned char *in, size_t avail,
                                size_t *used, short *pcm, size_t capacity,
                                mp3nav_frame_info *info);   /* plan 3, §6.1 */
```
- **`mp3nav_frame_decode`:**
  - Decodes the first valid frame at or after `in`, skipping junk before it.
  - Writes interleaved PCM and returns samples per channel (> 0), or a negative code.
  - `*used` is always set. It is ≥ 1 for every result except `TRUNCATED` and `ARG`, so a caller that
    advances by `*used` always makes progress.
  - `in` null with `avail` 0 is an empty input: `TRUNCATED`, `*used` = 0. `in` null with `avail` > 0
    is `ARG`. (MP3Nav's header does not say; a null pointer for an empty range is the C convention.)
  - `info` (if not null) is filled for every result > 0.
  - `version` is 0 = MPEG-1, 1 = MPEG-2, 2 = MPEG-2.5. `rate` is in Hz and `bitrate` in bit/s.
  - 2 × 1152 shorts of `capacity` always suffice.
  - No look-ahead past the frame is needed.
- **Starved frames:** frames that reference more reservoir than is held (after init, reset or damage)
  return `BAD`; their main data still enters the reservoir.

### 6.1 Stream API (plan 3; MP3Nav's `mp3nav.h` and `mp3nav_onstack.h`)
Headers `mp3nav_rs.h` (stream) and `mp3nav_rs_onstack.h` (run-on-stack) declare MP3Nav's stream
functions with the same names, types and values; `mp3nav_rs_frame.h` includes `mp3nav_rs_onstack.h`
and adds `mp3nav_frame_decode_onstack`. The one deliberate difference is `MP3NAV_ONSTACK_WORDS`:
1024 here (twice the T7 gate), 4096 in MP3Nav. A region sized by MP3Nav's value still works.
```c
#define MP3NAV_MAX_FRAME      1152   /* most samples per channel in one frame */
#define MP3NAV_MIN_WINDOW     4096   /* input window bytes */
#define MP3NAV_DEFAULT_WINDOW 8192
typedef enum { MP3NAV_OK = 0, MP3NAV_ERR_FORMAT = -1, MP3NAV_ERR_UNSUP = -2,
               MP3NAV_ERR_DECODE = -3, MP3NAV_ERR_ARG = -4 } mp3nav_result;
typedef struct {
   size_t (*read)(void *ptr, size_t size, size_t nmemb, void *datasource);
   int    (*seek)(void *datasource, long long offset, int whence); /* SEEK_SET 0, SEEK_END 2; 0 = ok */
   int    (*close)(void *datasource);                             /* never called */
   long   (*tell)(void *datasource);                              /* -1 = failure */
} mp3nav_callbacks;
typedef struct mp3nav_stream mp3nav_stream;
size_t mp3nav_memsize(size_t window);
mp3nav_result mp3nav_open(mp3nav_stream **out, void *mem, size_t memsize,
                          void *datasource, const mp3nav_callbacks *cb);
mp3nav_result mp3nav_open_memory(mp3nav_stream **out, void *mem, size_t memsize,
                                 const void *data, size_t len);
int  mp3nav_read(mp3nav_stream *s, short *pcm, int capacity);
int  mp3nav_channels(const mp3nav_stream *s);
long mp3nav_rate(const mp3nav_stream *s);
long long mp3nav_duration(const mp3nav_stream *s);
int  mp3nav_duration_exact(const mp3nav_stream *s);
int  mp3nav_seek(mp3nav_stream *s, long long sample);
long long mp3nav_tell(const mp3nav_stream *s);
unsigned long mp3nav_skipped_frames(const mp3nav_stream *s);
void mp3nav_close(mp3nav_stream *s);
/* mp3nav_rs_onstack.h */
#define MP3NAV_ONSTACK_WORDS 1024u   /* 4 KB: twice the interim T7 gate */
typedef void (*mp3nav_job_fn)(void *arg);
typedef void (*mp3nav_run_on_stack_fn)(mp3nav_job_fn fn, void *arg,
                                       void *stack_base, unsigned long stack_words);
mp3nav_result mp3nav_open_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                                  mp3nav_stream **out, void *mem, size_t memsize,
                                  void *datasource, const mp3nav_callbacks *cb);
int mp3nav_read_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                        mp3nav_stream *s, short *pcm, int capacity);
int mp3nav_seek_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                        mp3nav_stream *s, long long sample);
```
- **Memory:**
  - `mp3nav_memsize(w)` = the fixed part + max(w, `MIN_WINDOW`), rounded up to a multiple of 8.
  - The fixed part (the frame decoder, a one-frame PCM buffer and the stream fields) is at most
    30,112 bytes (MP3Nav's), so `mp3nav_memsize(MP3NAV_DEFAULT_WINDOW)` ≤ 38,312.
  - Every byte of a stream's state lives in `mem`, so any number of streams can be open at once.
  - The memory beyond the fixed part is the input window.
- **Arguments:**
  - `open` returns `ERR_ARG` when `out`, `mem`, `cb` or `cb->read` is null, `mem` is not 8-aligned,
    or `memsize` < `mp3nav_memsize(MIN_WINDOW)`. `open_memory` does the same, and also rejects a
    null `data` with `len` > 0. `*out` is written only on `OK`.
  - With a null stream:
    - `read` and `seek` return `ERR_ARG`;
    - `channels` and `rate` return 0, `duration` returns −1 and `duration_exact` 0;
    - `tell` and `skipped_frames` return 0;
    - `close` does nothing.
  - `read` returns `ERR_ARG` for a null `pcm` or a `capacity` < 1.
  - After any call returns `ERR_DECODE`, `read` and `seek` keep returning it. Argument errors are
    checked first: a null `pcm` or a `capacity` < 1 gives `ERR_ARG` even then.
- **Source:**
  - The read callback is called as `read(buf, 1, n, datasource)`. It returns the bytes delivered,
    which may be fewer than `n`; 0 means end of input.
  - **Seekable source:** `seek` and `tell` are both non-null, and at open `tell` succeeds and
    `seek(0, SEEK_END)`, `tell` and a seek back succeed. Offsets in this section are relative to the
    position `tell` gave at open. The file length is measured, and the source is put back.
  - **Forward-only source:** any other source. It has no length, and `seek` returns `ERR_UNSUP`. A
    seek or tell callback that fails after open is a source failure (`ERR_DECODE`).
  - `open_memory` is a seekable source of length `len`, read through the window like the callbacks.
  - **Output does not depend on how the input arrives.** The PCM and sample counts are the same:
    - for every window size;
    - for every way the read callback splits the data (1 byte at a time, ragged);
    - for callbacks and memory.
    - One exception, accepted under R9: when zero bytes run to the end of a full window, the
      frame before them is confirmed. On crafted input, a false sync followed by more zeros than
      a small window holds can therefore be accepted with one window size and rejected with a
      larger one.
    A forward-only source differs only where this section says so.
- **Open:**
  1. **ID3v2 tags at the start** are skipped, any number in a row.
     - A tag is `ID3`, a version byte 2–4, a revision byte, a flags byte, then four size bytes each
       below 0x80 (syncsafe).
     - The tag spans 10 + size bytes, plus 10 more when flag 0x10 (footer) is set.
     - A seekable source skips it by seek; a forward-only one reads and discards it.
     - Anything else is not a tag.
  2. **Audio range (seekable):** the file without an ID3v1 tag and an APEv2 tag at its end.
     - The ID3v1 tag is `TAG` at length − 128.
     - The APEv2 tag ends at the end of the file or just before an ID3v1 tag. It has the 32-byte
       footer `APETAGEX`, with the tag size (LE u32 at footer + 12; it counts the items and the
       footer) and the flags (LE u32 at footer + 20; bit 31 means a 32-byte header precedes it).
     - A tag is excluded only when it lies after the first frame.
     - No byte past the audio range is decoded.
     - On a forward-only source the range runs to the end of input.
  3. **First frame:** the first offset after the tags, within 131,072 bytes, where a valid header (§4.1)
     starts and is **confirmed**. (0.8: was 65,536. The HydrogenAudio pack puts exactly 65,536 junk
     bytes before a first frame.)
     - Confirmed: the next non-zero byte after the frame starts a header compatible with it. The
       frame is also confirmed when only zero bytes follow it before the end of the audio range (or
       of the input), or before the end of a full window. A header that the end of a full window
       cuts off is taken as compatible.
     - Compatible: the same version, layer, sample rate and channel count.
     - A candidate whose frame is not wholly in the input cannot be confirmed. The search limit
       counts whole headers: one that starts within the 131,072 bytes but ends past them is outside.
     - No confirmed frame → `ERR_FORMAT`.
     - `channels` and `rate` come from this frame.
  4. **Xing/Info tag:** a Layer III first frame is a tag frame when it holds `Xing` or `Info` at byte
     4 + side_info_len. That is the offset without CRC, checked first, because LAME writes the tag
     there even in protected frames. For a protected frame, byte 6 + side_info_len is checked next.
     - **Fields:** after the 4-byte id come the flags (BE u32), then the frame count F (flag 1, BE u32),
       the byte count B (flag 2, BE u32; it counts the tag frame), the TOC (flag 4, 100 bytes) and a
       quality word (flag 8, 4 bytes).
     - **LAME extension:** if the next 4 bytes are `LAME`, `Lavf` or `Lavc`, the encoder delay D is
       the 12 bits at extension + 21 and the padding P the next 12 bits.
     - A field that does not fit in the frame is absent; F = 0 is absent.
     - **VBRI tag (0.8):** with no `Xing` or `Info` id, a Layer III first frame is also a tag frame
       when it holds `VBRI` at byte 36 (32 bytes after the header, in every mode). The byte count
       (BE u32 at id + 10) is B; it counts the tag frame. The frame count (BE u32 at id + 14) counts
       the tag frame too, so F is that count − 1. The tag is VBR, with no TOC and no LAME extension:
       its delay, quality and seek table are not used, so the output is not trimmed.
     - The tag frame is not played.
     - The first audio frame is the frame after the tag frame, or the first frame when there is no
       tag. Decoded samples are numbered from 0 at its first sample.
     - **Numbering counts frame slots:** every later frame the stream consumes advances the
       numbering by spf, whether it is decoded or dropped (`BAD` or incompatible). A dropped frame
       therefore leaves a gap in the output instead of shifting the trim, `tell` or a seek's frame
       index. A frame cut off at the end of the input does not count.
  5. **Joined files (seekable, F and B present):** if a valid header starts at (tag frame offset + B)
     and that offset is inside the audio range, the tag describes only the first part. The stream is
     then *joined*: there is no end trim, the duration is estimated, and `duration_exact` is 0.
     - A forward-only source cannot check this; it plays to the tag's length.
  6. **Bitrate scan (seekable):** walk at most 64 frames from the first audio frame, frame by frame
     (by frame length), stopping at the first offset that holds no compatible header.
     - The mean bitrate is the mean of their bitrates.
     - The stream is **CBR** when all of them have one bitrate and the tag (if any) is `Info`.
     - The stream is then put back at the first audio frame.
- **Read:**
  - Frames are decoded in order, by the §4 frame decoder, from the window.
  - `capacity` counts samples per channel: `pcm` holds `capacity` × channels interleaved shorts,
    and `read` returns samples per channel (> 0), 0 at the end, or a negative result.
  - Each `read` returns samples of at most one frame, up to `capacity`. The rest of a frame comes
    out in the next calls. A call may decode or drop several frames before it has samples to return.
  - **Skipped and counted in `skipped_frames`:**
    - frames the frame decoder returns `BAD`;
    - frames not compatible with the first frame (not decoded; the bit reservoir is dropped, as for
      other junk);
    - a frame cut off by the end of the input or of the audio range.
  - **Not counted:**
    - the tag frame;
    - the frames dropped during a seek's pre-roll;
    - after a seek's decoder reset, frames the frame decoder returns `BAD` before the first frame
      decodes. They are starved by the reset, not damaged. This covers a landing at or after t,
      which leaves no pre-roll. Incompatible and cut-off frames still count.
  - **After junk:** when a non-zero byte has been skipped, the next frame must be confirmed as at
    open. Otherwise its first byte is junk and the search goes on.
  - **Gapless trim:** with the LAME extension, the output starts at decoded sample D + 529.
    - With F as well, it ends before decoded sample F × spf + 529 − P (spf is the samples per
      frame). That end bound applies only when the stream is not joined, and it is capped at what
      decodes.
    - Without the extension, every decoded sample is output.
  - `read` returns 0 at the end of the output (or of the input) and on every later call, unless a
    seek repositions the stream.
- **Duration** (in output samples):
  - **Exact** (`duration_exact` = 1), when F is present and the stream is not joined:
    - with the extension: min(F × spf, F × spf + 529 − P) − (D + 529), at least 0;
    - without it: F × spf.
  - **Estimated** (seekable source otherwise): ⌊(audio range end − first audio frame offset) × 8 ×
    rate ÷ mean bitrate⌋, minus D + 529 when the extension is present, at least 0.
  - **Otherwise −1.**
- **Seek** (sample = output position, clamped to [0, duration], or to ≥ 0 when duration is −1):
  - A forward-only source returns `ERR_UNSUP`. A source failure returns `ERR_DECODE`.
  - **Seek to 0:** the stream returns to its state just after open, and its output repeats exactly.
  - **Otherwise:**
    - The decoded target is t = sample + (D + 529 if the extension is present).
    - **Byte map from decoded position x:**
      - For a `Xing` tag with TOC, F and B (both non-zero): percent p = x × 100 ÷ (F × spf), with
        TOC[100] taken as 256. The offset is linear interpolation of TOC[⌊p⌋] and TOC[⌊p⌋ + 1] at
        p's fraction, × (B − tag frame length) ÷ 256, from the first audio frame. The table is read
        as fractions of the audio bytes, which B includes with the tag frame. On the LAME fixtures
        this reading lands within ±1 frame; measuring from the tag frame instead runs up to 2.4
        frames ahead.
        - The table covers x up to F × spf. Past it (a joined stream), the offset is the tag frame
          offset + B + (x − F × spf) × mean bitrate ÷ (8 × rate).
      - Otherwise: offset = first audio frame + x × mean bitrate ÷ (8 × rate).
      - Every offset is clamped to the audio range.
    - **Pre-roll:** start at the first confirmed frame at or after map(max(0, t − 10 × spf)). Take its
      decoded index k (below), reset the frame decoder, and set the position to k × spf. Then decode
      and discard frames until the position reaches t. `read` continues from there.
      - The search confirms that frame as after junk, and it has no byte limit: zero bytes and junk
        are skipped at §7's per-byte cost.
    - **Landing index k:**
      - CBR: k = round((frame offset − first audio frame offset) ÷ A), where A = spf × bitrate ÷
        (8 × rate) is the exact mean frame length.
      - Otherwise k = round(inverse map(frame offset) ÷ spf).
      - Either way k is at least ⌊t ÷ spf⌋ − 20, so the pre-roll walk decodes or drops at most
        21 frames. The search before it can also drop incompatible frames; each one is consumed
        whole, so the per-byte bound covers it.
        Without that floor, a TOC that is not monotone can put k far below t.
    - `tell` after the seek is max(sample, position − (D + 529 if present)).
  - **Accuracy:**
    - **CBR:** sample-exact. The output after a seek equals the full decode's output from the
      target, bit for bit.
    - **Otherwise:** an estimate. With a `Xing` TOC it is within one frame of the target on the
      fixtures. With the mean-bitrate map it follows how far the local bitrate strays from the mean
      (3 frames on `valid/m1_vbr5_mono_clicks.mp3`). Neither is
      guaranteed.
    - **The end bound after a non-CBR seek** applies at the estimated position.
      - A landing m frames late outputs min(m × spf, P − 529) samples of the encoder's padding past
        the music.
      - A landing m frames early ends m × spf samples before the music does.
- **`tell`:** the output position of the next sample `read` returns. It is exact except after a
  non-CBR seek.
- **Run on stack:**
  - The `_onstack` variants pass a job to `ros`, which runs it with sp at
    (stack_base + 4 × stack_words) & ~7.
  - Each variant returns what its plain call returns.
- **Limits:**
  - T7 applies to every stream call (open, read, seek).
  - §7's bounded work applies per call: at most 2,000,000 instructions per frame decoded, dropped or
    scanned, plus 16 per byte skipped or read, plus 1,024 per rejected header candidate. A rejected
    header candidate is a position where a valid header parses but the stream does not accept the
    frame there (not confirmed, or cut off).
    - The candidate term only matters for junk dense in valid headers, which only crafted input
      has: random bytes hold about one valid header per 2,900 bytes.
    - Measured on 2 MiB of such junk: about 500 instructions per rejected candidate through the
      stream, and 53–67 through the frame API, whose calls return at each candidate. Plan 5
      targets the stream's cost.
    - **Zero-run scan (plan 4).** A frame followed by zero bytes is confirmed by scanning the zero
      run to its first non-zero byte (Open step 3). Per call, that scan examines each byte at most
      once, plus fewer than 64 bytes per header candidate:
      - a run of 64 or more zero bytes, once scanned, is remembered (its start and its end, or the
        end of what is held) until the search passes it;
      - a shorter run may be scanned again.
      This replaces plan 3's single remembered run, which crafted layouts defeated (look-aheads
      alternating between a long run and short ones, or moving backwards through one run: up to
      6.1× the bound on ARM). The answers do not change, only their cost.
## 7. Damaged input
- **Any byte sequence:**
  - No panic (proven by the link) and no out-of-bounds access (safe Rust).
  - Each call decodes at most one frame and ends within 2,000,000 ARM instructions plus 16 per byte
    of junk skipped (the stream adds 1,024 per rejected header candidate, §6.1 Limits).
- **Header:** reserved fields, bitrate index 15, free format → skipped, as junk or `BAD`.
- **Layer III:**
  - `big_values` > 288 → `BAD`.
  - `window_switching_flag` = 1 with `block_type` 0 → `BAD`.
  - `part2_3_length` past the main data held → `BAD`.
  - Region boundaries past 576 are clamped.
  - Scalefactor or Huffman reads past `part2_3_length` stop there, and unread lines are 0.
  - Count1 values past line 576 are dropped.
- **Zero bytes between frames** (any number, as broken muxers and stream rips leave them): skipped
  like other junk, and the bit reservoir carries across them. The frames after a gap decode exactly
  as if the gap were absent.
- **Other junk between frames** (any non-zero byte skipped before a frame, including the bytes of a
  frame whose sync or header is damaged): the bit reservoir is dropped, so frames that reference main
  data from before the junk are starved (`BAD`) instead of decoding misaligned main data. Every
  Layer I or II frame, decoded or dropped, drops it the same way, because it carries no Layer III
  main data. (Ledger R31, R35.)
- **Layers I and II:**
  - These make the frame `BAD`: a Layer I allocation of 15; fields (allocation through the last
    sample) that need more bits than the frame holds. Scalefactor index 63 is not an error (§4.3).
  - `BAD` is decided before any filter state changes. Codes the standard leaves unused are not
    errors (§4.3).
  - A decoded Layer I or II frame also clears the Layer III overlap, so a Layer III frame after it
    starts the hybrid filter bank from silence.
  - A Layer III frame whose damaged layer bits read I or II is decoded as that layer when its fields
    pass these checks. The frame API cannot tell it from a real one; plan 3's stream layer checks
    consecutive headers.
- **Corpus:** every file in MP3Nav's `tests/fixtures/{malformed,fuzz,cve}` decodes to the end
  under these rules. So do the malformed set (below) and, when `MP3NAV_HA` names it, the
  HydrogenAudio decoder test pack (228 files, never committed).
- **Bounded work, shown three ways (plan 4):**
  - **The argument.** `docs/bounded-work.md` lists every loop, in both APIs, whose iteration count
    depends on the input, with its bound in terms of frames (decoded, dropped or scanned), bytes and
    rejected header candidates, and why it holds. That includes window fills, the tag and Xing
    parsers, the bitrate scan and the seek walk.
  - **The counters.** Host builds with the `work` feature count, per call:
    - bytes examined by search loops (sync search, non-zero checks, zero-run scan);
    - bytes moved by window compaction;
    - rejected header candidates C;
    - frames decoded, dropped or scanned F;
    - B, the bytes held at the call's start plus the bytes the call reads.
    The document states each counter's per-call invariant. Search loops examine at most
    3 × B + 64 × C bytes. Compaction moves at most a × B + W × (F + 2) bytes (W the window size),
    with a ≤ 8 derived there. The fuzz targets and `tools/work_checks.py` assert the invariants on
    every call they make.
  - **ARM.** Every call on the fuzz corpus, the malformed set and the junk kinds meets the
    instruction bound (§8, ARM replay).
- **Malformed set:** `tools/make_malformed.py` generates it deterministically from the valid,
  container and stream fixtures and the Layer I/II set:
  - each file cut at 16 evenly spaced points, at every byte of its first frame's first 64 bytes,
    and at 8 evenly spaced points in the rest of that frame;
  - ID3v2: size 0, size past the end, a size byte with bit 7 set, the footer flag without a footer,
    two tags back to back;
  - APEv2: size under 32, size past the start of the file, item count 2³² − 1, each with and without
    an ID3v1 tag after it;
  - Xing/LAME: F = 0, F = 2³² − 1, B = 0, B past the end, a TOC of all 0, of all 255 and decreasing,
    delay and padding 4,095 each, each flag set with its field cut off;
  - the first frame's header with each field set to each of its values in turn: version, layer,
    bitrate index, sample-rate index, mode, emphasis.
- **Fuzzing (plan 4):** two libFuzzer targets (§8). On any input, neither may:
  - panic (debug assertions and overflow checks are on);
  - access out of bounds (ASan);
  - take over 10 s or 2 GiB;
  - break a work invariant on any call.
  The stream target also checks that:
  - the same bytes give the same output (`open`'s result, PCM, `skipped_frames`, duration and
    `tell`) through the read pattern and capacity the input selects as through whole reads and a
    capacity of 2,304. The window size and seekability stay the same;
  - on a seekable source, the PCM and `tell` after `seek(t)` do not depend on whether the stream
    read before seeking;
  - `open` on a stream used for other input gives the same output as `open` on a fresh one.
- **Stream API (§6.1):**
  - For any bytes, through any window, read pattern, seekability and seek target, `open`, `read` and
    `seek` never panic, never read out of bounds and always return.
  - Tag fields that point past the input, Xing fields that make no sense (a huge F, B past the end,
    a TOC that is not monotonic) and a delay or padding larger than the stream never cause an
    out-of-bounds read. The output is the decoded samples inside the computed range, possibly none.
- **Mutation:** deterministic bit-flip mutation of the valid fixtures (fixed seed) never violates
  the above.

## 8. Verification
- **Fixtures:**
  - `MP3NAV_FIXTURES` (default `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures`):
    `valid/` (except `ff_*`, which are free format), `container/`, `malformed/`, `fuzz/`, `cve/`.
  - Music excerpts in `MP3NAV_MUSIC`, optional, never committed: `music_128k_stereo.mp3` and
    `music_320k_stereo.mp3`.
  - The HydrogenAudio pack in `MP3NAV_HA`, optional, never committed
    (`C:\.Claude_MP3_Rockbox\mp3_test_files`).
- **Reference decoder:** FFmpeg's float decoders (`-c:a mp3float`, `mp2float`, `mp1float`, output
  `f32le`), as a black box.
  - The decoder's output and FFmpeg's are aligned by cross-correlation (lag within ±4,608).
  - 2,304 samples are dropped at each end, and the reference is clipped to 16-bit range.
- **Stream checks (§6.1):**
  - The stream's total samples equal FFmpeg's output length on every valid fixture, every
    `container/` and `stream/` fixture and the Layer I/II set.
  - Its PCM equals the frame decoder's output over the same frames, trimmed.
  - **The three stream cases:**
    - zero bytes (0, 1 or 2) after every frame of each valid fixture give the clean file's output,
      sample for sample, with the same `skipped_frames`;
    - `stream/lame_cbr128_crc.mp3` (Info tag in a CRC-protected frame) gives FFmpeg's length
      (44,100), exact;
    - `container/lame_vbr2_joint.mp3` joined to itself gives (2F + 1) × 1152 − (D + 529) samples,
      `duration_exact` 0, and each copy bit-identical to the single file.
- **Fuzzing (§7):** cargo-fuzz (libFuzzer) on Linux (WSL2 here), nightly, ASan,
  `--debug-assertions`.
  - **Targets.** `frame` runs the frame API over the whole input, advancing by `used`. `stream`
    takes its first 8 bytes as settings (window size, read pattern, seekability, capacity and up to
    3 seek targets; the plan gives the layout) and the rest as the input.
  - **Seeds.** Every fixture (`valid/`, `container/`, `stream/`, `malformed/`, `fuzz/`, `cve/`,
    `is_topband/`), the Layer I/II set and the junk kinds, each cut to its first 32,768 bytes, with
    `-max_len=32768` and a dictionary of sync words and tag ids. Music excerpts and the
    HydrogenAudio pack are never seeds: they are not ours to share.
  - **The campaign.** 24 h of wall-clock time, 4 workers per target (8 of this machine's 16 cores).
    A fix made during the campaign restarts the 24 h.
  - **Findings.** Each gets a reproducer in `fuzz/regress/<target>/` and a fix. `cargo test` replays
    every reproducer through the same checks on any host, without libFuzzer.
- **ARM replay (§7):** run through both APIs in both profiles:
  - the minimized corpus of each target;
  - the malformed set;
  - all 8 junk kinds, all now gated;
  - the HydrogenAudio pack, when present.
  Each must show no fault and no unaligned access, T7, every call within §7's instruction bound, and
  PCM equal to the host's.
- **ARM checks:** the Unicorn harness copied from `C:\.Claude_Garmin\scripts\mp3_bench` (our own code,
  relicensed here). It measures instructions per frame, stack (painted), state size and unaligned
  accesses, and tests a Thumb caller.

## 9. Plans
| Plan | Scope | Ends when |
|---|---|---|
| 1 | Workspace, Layer III frame decoder (MPEG-1/2/2.5), frame C API, host and ARM test tooling | T1, T2, T6 and §7 pass for Layer III; T3–T5 and T7 meet their interim gates |
| 2 | Layers I and II | T1, T2 and §7 pass on the Layer I/II fixtures |
| 3 | Stream API (MP3Nav-compatible, §6.1) | §8's stream checks pass (FFmpeg's sample counts on every valid, container, stream and Layer I/II file; the three stream cases); CBR seeks are sample-exact; all input paths give identical output; on ARM the stream's PCM equals the host's, and T7 and §7 hold for every stream call on the corpus and the gated junk kinds (crafted zero-run layouts that defeat the confirmation memo are plan 4's, §6.1 Limits) |
| 4 | Hardening: the bounded zero-run scan, the work counters and their argument, the fuzz campaign, the malformed set, the ARM replay | the work invariants hold on every input the tools see; 24 h of fuzzing (4 workers per target) finds nothing; the ARM replay passes on the final corpus |
| 5 | Speed and size | T3–T5, T7 and T8 final gates |
| 6 | Firmware: a v46 build with MP3Nav-RS in place of MP3Nav; tested on the unit | hardware listening test |
