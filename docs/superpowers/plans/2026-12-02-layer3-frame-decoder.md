# MP3Nav-RS Plan 1: Layer III Frame Decoder Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A no_std, panic-free, fixed-point MPEG-1/2/2.5 Layer III frame decoder in Rust. Behind
MP3Nav's frame C API, it meets the precision, memory and damaged-input requirements on ARM1176.

**Architecture:**
- **`mp3nav-core`** (safe, `no_std`): a pipeline of small modules, each tested on the host against
  an f64 model of the ISO formula.
  - Bit reader → header → side info → reservoir → scalefactors → Huffman → requantisation → stereo →
    hybrid filter bank (reorder, alias, IMDCT, overlap) → polyphase synthesis.
  - `Decoder` ties them together.
- **`mp3nav-ffi`**: exposes `Decoder` as MP3Nav's frame API and carries the panic-free link check.
- **Verification:**
  - Python tools compare whole files against FFmpeg's float decoder.
  - The ARM1176 Unicorn harness measures instructions, stack and alignment.

**Tech Stack:**
- Rust 2024 (stable for host tests; nightly + `-Z build-std=core` for `armv6-none-eabi`).
- No crates.
- Python 3 with numpy and unicorn.
- FFmpeg as a black-box reference.
- Arm GNU Toolchain 14.2.

**Spec:** `spec/SPEC.md`. Read §2 (clean-room rules) before anything else.

## Global Constraints
- **Clean room (SPEC §2):**
  - Never open libMAD, Rockbox, MP3Nav `src/` or `vendor/`, Helix, pvmp3, FFmpeg, mpg123, LAME, or
    `C:\.Claude_MP3_Rockbox\mp3nav-rs-probe` source.
  - Table sources: PDMP3 @ `2a206a3ada78ec4d13434847f05f50097c60c36a` (Unlicense) and minimp3 @
    `48e3a085f0e1a99446b34614e1e7f17f09dc2e82` (CC0-1.0), fetched by `tools/fetch_refs.py`, or
    computed from ISO formulas.
  - Add a `PROVENANCE.md` line for every table and algorithm.
- **Code rules:**
  - `crates/mp3nav-core`: `#![no_std]`, `#![forbid(unsafe_code)]`, no dependencies, no `f32`/`f64`
    outside `#[cfg(test)]`, `tests/` and `examples/`.
  - No local array larger than 256 bytes in library code; working buffers live in `Decoder`.
  - An all-zero `Decoder` is a valid freshly reset decoder.
- **Number formats:**
  - Spectral and subband samples: `i32` Q26 (value × 2^26), saturating at `i32::MIN`/`i32::MAX`.
  - PCM: `i16`, round to nearest with halves up, saturating.
- **Fixtures:**
  - `MP3NAV_FIXTURES` (default `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures`).
  - "Layer III valid fixtures" = `valid/m1_*.mp3`, `valid/m2_*.mp3`, `valid/m25_*.mp3` (not `ff_*`,
    not `l2_*`).
  - Optional music: `MP3NAV_MUSIC` (`music_128k_stereo.mp3`, `music_320k_stereo.mp3`).
- **Licence and commits:**
  - Licence `MIT OR Apache-2.0` on every crate.
  - Every commit message ends with:
    ```
    Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
    Claude-Session: https://claude.ai/code/session_015k5jnvgz1hwMwUqghqGcvX
    ```
- **Commands:**
  - Host tests: `cargo test -p mp3nav-core`.
  - ARM build: `cargo +nightly build -p mp3nav-ffi --release --target armv6-none-eabi -Z build-std=core`
    with `RUSTFLAGS="-C target-cpu=arm1176jzf-s"`.

## Review Focus
1. **A stream that starts mid-file, or decoding after `reset()`:** frames that reference missing
   reservoir return `Bad`, never garbage PCM, and decoding recovers within 2 frames
   (Task 10, `starts_mid_stream_recovers`).
2. **Damaged side info:** `part2_3_length` past the main data, `big_values` 288 with regions past
   576, count1 running off line 576. Reads must stop at the boundary and leave zeros
   (Task 5, `huffman_stops_at_end_bit`; Task 10, `malformed_corpus_terminates`).
3. **Block-type transitions** (long → start → short → stop → long, and mixed blocks): output must be
   continuous through the overlap (Task 8, `overlap_all_block_type_pairs`).
4. **MPEG-2/2.5 intensity stereo with illegal positions:** those bands fall back to MS or plain
   stereo, never a zero channel (Task 7, `lsf_intensity_illegal_position`).
5. **Loud, clipped masters:** every stage saturates instead of wrapping
   (Task 6, `requant_saturates`; Task 9, `synth_saturates_not_wraps`).

---

### Task 1: Workspace, bit reader, frame header, CRC

**Files:**
- Create: `Cargo.toml`:
  - workspace members `crates/mp3nav-core` and `crates/mp3nav-ffi`;
  - `default-members = ["crates/mp3nav-core"]`, so host `cargo build`/`test` never builds the
    `no_std` staticlib;
  - `[profile.release]` with `lto = true`, `codegen-units = 1`, `panic = "abort"`,
    `overflow-checks = false`;
  - `[profile.release-size]` with `inherits = "release"`, `opt-level = "s"`.
- Create: `.gitignore`
  (`/target`, `/refs`, `__pycache__/`), `LICENSE-MIT`, `LICENSE-APACHE` (the official Apache-2.0 text
  from https://www.apache.org/licenses/LICENSE-2.0.txt), `README.md`, `PROVENANCE.md`
- Create: `crates/mp3nav-core/Cargo.toml`, `src/lib.rs`, `src/bits.rs`, `src/header.rs`, `src/crc.rs`
- Create: `crates/mp3nav-ffi/Cargo.toml` (`[lib] crate-type = ["staticlib"]`, `test = false`,
  `doctest = false`; depends on `mp3nav-core`) and `src/lib.rs` (`#![no_std]` only; Task 11 fills it in).
  It is built only for ARM.
- Create: `tools/fetch_refs.py`
- Test: `crates/mp3nav-core/tests/common/mod.rs`, `crates/mp3nav-core/tests/header.rs`

**Interfaces:**
- Produces, in `mp3nav_core::bits`:
  - `BitReader<'a>`
  - `BitReader::new(data: &'a [u8]) -> Self`
  - `BitReader::at(data: &'a [u8], bit: usize) -> Self`
  - `read(&mut self, n: u32) -> u32` (n ≤ 32; bits past the end read as 0)
  - `peek(&self, n: u32) -> u32`
  - `skip(&mut self, n: usize)`
  - `pos(&self) -> usize` (bit position)
- Produces, in `mp3nav_core::header`:
  - `enum Version { Mpeg1, Mpeg2, Mpeg25 }`, `enum Layer { I, II, III }`,
    `enum Mode { Stereo, JointStereo, DualChannel, Mono }`
  - `struct Header { version, layer, protected: bool, bitrate: u32 /* bit/s */, sample_rate: u32, padding: bool, mode: Mode, mode_extension: u8, frame_len: usize }`
  - Methods: `channels() -> usize`, `granules() -> usize`, `samples_per_frame() -> usize`,
    `side_info_len() -> usize` (Layer III; 0 for others), `is_lsf() -> bool`
  - `enum HeaderError { NoSync, Reserved, FreeFormat, BadBitrate, BadSampleRate }`
  - `parse_header(b: [u8; 4]) -> Result<Header, HeaderError>`
  - `find_frame(data: &[u8]) -> Option<(usize, Header)>`: the first offset whose 4 bytes parse
  - `crc_ok(frame: &[u8], h: &Header) -> Option<bool>`: `None` if unprotected; Layer III only in this
    plan
- Produces, in `mp3nav_core::crc`: `crc16(data: &[u8]) -> u16` (polynomial 0x8005, initial value
  0xFFFF, MSB first)
- Produces, in `tests/common/mod.rs`: `fixtures() -> PathBuf`, `layer3_valid() -> Vec<PathBuf>`,
  `read(p) -> Vec<u8>`, `BitWriter` (MSB-first `put(value, nbits)`, `bytes()`)
- Produces, in `tools/fetch_refs.py DEST`:
  - Downloads `pdmp3.c` (SHA-256 `3fa7df3b90d47696e656cb0d277296f19048832432c4b2a0584b64c71bfc1ff7`)
    and `minimp3.h` at the pinned commits into `DEST`.
  - Records the minimp3 SHA-256 on its first run and fails on any mismatch afterwards.

- [ ] **Step 1: Write the failing tests** in `tests/header.rs`:
```rust
use mp3nav_core::header::*;
#[test] fn mpeg1_l3_128k() { let h = parse_header([0xFF,0xFB,0x90,0x64]).unwrap();
  assert_eq!((h.version, h.layer, h.protected, h.bitrate, h.sample_rate, h.padding), (Version::Mpeg1, Layer::III, false, 128_000, 44_100, false));
  assert_eq!((h.mode, h.mode_extension, h.frame_len, h.channels(), h.granules(), h.side_info_len()), (Mode::JointStereo, 2, 417, 2, 2, 32)); }
#[test] fn padding_adds_one() { assert_eq!(parse_header([0xFF,0xFB,0x92,0x64]).unwrap().frame_len, 418); }
#[test] fn mpeg2_l3_mono() { let h = parse_header([0xFF,0xF3,0x48,0xC4]).unwrap();
  assert_eq!((h.version, h.bitrate, h.sample_rate, h.frame_len, h.mode, h.side_info_len(), h.samples_per_frame()), (Version::Mpeg2, 32_000, 16_000, 144, Mode::Mono, 9, 576)); }
#[test] fn mpeg25_l3() { let h = parse_header([0xFF,0xE3,0x18,0xC4]).unwrap();
  assert_eq!((h.version, h.bitrate, h.sample_rate, h.frame_len), (Version::Mpeg25, 8_000, 8_000, 72)); }
#[test] fn layer1_and_2_lengths() { assert_eq!(parse_header([0xFF,0xFF,0x90,0x00]).unwrap().frame_len, 312);
  assert_eq!(parse_header([0xFF,0xFD,0xA0,0x00]).unwrap().frame_len, 626); }
#[test] fn rejects() {
  assert_eq!(parse_header([0xFF,0x7B,0x90,0x64]), Err(HeaderError::NoSync));
  assert_eq!(parse_header([0xFF,0xEB,0x90,0x64]), Err(HeaderError::Reserved));   // version 01
  assert_eq!(parse_header([0xFF,0xF9,0x90,0x64]), Err(HeaderError::Reserved));   // layer 00
  assert_eq!(parse_header([0xFF,0xFB,0x00,0x64]), Err(HeaderError::FreeFormat));
  assert_eq!(parse_header([0xFF,0xFB,0xF0,0x64]), Err(HeaderError::BadBitrate));
  assert_eq!(parse_header([0xFF,0xFB,0x9C,0x64]), Err(HeaderError::BadSampleRate)); }
#[test] fn fixtures_chain() { /* for every valid/*.mp3 except ff_*: from find_frame's offset, jump by
  frame_len; every landing point with >= 4 bytes left, other than b"TAG", must parse; >= 20 frames each */ }
#[test] fn crc_fixture() { /* valid/m1_cbr128_crc_tone.mp3: every frame protected and crc_ok == Some(true);
  flipping bit 0 of frame 0's byte 6 (first side-info byte) makes crc_ok Some(false) */ }
#[test] fn bitreader_past_end_reads_zero() { let mut b = mp3nav_core::bits::BitReader::new(&[0xA5]);
  assert_eq!(b.read(4), 0xA); assert_eq!(b.read(8), 0x50); assert_eq!(b.read(32), 0); assert_eq!(b.pos(), 44); }
```

- [ ] **Step 2: Run** `cargo test -p mp3nav-core`. Expected: FAIL (unresolved imports).

- [ ] **Step 3: Implement** `bits.rs`, `header.rs` (bitrate and sample-rate tables from SPEC §4.1;
  frame length formulas from SPEC §4.1) and `crc.rs`. The CRC covers header bytes 2–3, then the
  `side_info_len()` bytes that follow the 2 stored CRC bytes; the stored CRC is bytes 4–5, big-endian.
  Write `tools/fetch_refs.py`, the licences, README (purpose, status, commands) and `PROVENANCE.md`
  (tables: bitrates and sample rates from ISO 11172-3/13818-3).

- [ ] **Step 4: Run** `cargo test -p mp3nav-core` and `python -P tools/fetch_refs.py refs`.
  Expected: all tests PASS; refs downloaded and hashes verified.

- [ ] **Step 5: Commit**: `git add -A && git commit -m "core: workspace, bit reader, frame header, CRC"`
  (with the attribution lines).

### Task 2: Layer III side information

**Files:** Create `crates/mp3nav-core/src/l3/mod.rs`, `src/l3/sideinfo.rs`. Test:
`tests/sideinfo.rs`.

**Interfaces:**
- Consumes: `BitReader`, `Header` (Task 1).
- Produces, in `mp3nav_core::l3::sideinfo`:
  - `#[derive(Clone, Copy, Default, Debug, PartialEq)] struct GranuleChannel { part2_3_length: u16, big_values: u16, global_gain: u8, scalefac_compress: u16, window_switching: bool, block_type: u8, mixed_block: bool, table_select: [u8; 3], subblock_gain: [u8; 3], region0_count: u8, region1_count: u8, preflag: bool, scalefac_scale: bool, count1table_select: bool }`
    (all fields `pub`)
  - `struct SideInfo { main_data_begin: u16, private_bits: u8, scfsi: [[bool; 4]; 2], gr: [[GranuleChannel; 2]; 2] }`
  - `enum SideInfoError { Short, BigValues, BlockType }`
  - `parse(side: &[u8], h: &Header) -> Result<SideInfo, SideInfoError>`
  - When `window_switching` is set, `region0_count`/`region1_count` hold the implied values of
    11172-3 2.4.2.7 (and 13818-3 for LSF).
  - LSF has no `preflag` bit (left `false`).

- [ ] **Step 1: Failing tests** in `tests/sideinfo.rs`, using `BitWriter` to build side info field
  by field in the standard's order:
  - `mpeg1_stereo_roundtrip`: `main_data_begin` 300, private 5, scfsi ch0 `[t,f,t,f]`, four
    granule-channels with `window_switching` false and all fields distinct → `parse` returns
    exactly them.
  - `mpeg1_mono_roundtrip`, `lsf_stereo_roundtrip` and `lsf_mono_roundtrip`: the same, with LSF
    `main_data_begin` 200 and `scalefac_compress` 300 (9 bits).
  - `window_switching_fields`: `block_type` 2 with `mixed` true, `table_select[0..2]` and the 3
    `subblock_gain` values round-trip.
  - `big_values_289_is_error` → `Err(BigValues)`.
  - `ws_with_block_type_0_is_error` → `Err(BlockType)`.
  - `short_slice_is_error` → `Err(Short)`.
  - `fixtures_parse`: every frame of every Layer III valid fixture parses. MPEG-1
    `main_data_begin` ≤ 511 (LSF ≤ 255), and every `part2_3_length` ≤ 4,095.
- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test sideinfo`. Expected: FAIL.
- [ ] **Step 3: Implement** `parse` per 11172-3 2.4.1.7 and the 13818-3 LSF syntax (field widths in
  SPEC §4.2).
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: side information"`.

### Task 3: Bit reservoir

**Files:** Create `src/l3/reservoir.rs`. Test: `tests/reservoir.rs`.

**Interfaces:**
- Produces:
  - `pub const RESERVOIR_BYTES: usize = 2048;`
  - `#[repr(C)] struct Reservoir { buf: [u8; RESERVOIR_BYTES], len: u16 }` (zero-valid)
  - `reset(&mut self)`
  - `push_frame(&mut self, main_data_begin: usize, frame_main: &[u8]) -> Option<core::ops::Range<usize>>`
    - Appends `frame_main`, keeping at most 511 bytes of older history.
    - Returns the range in `bytes()` where this frame's main data starts (`main_data_begin` bytes
      before `frame_main`) and runs to the end.
    - Returns `None` (starved) when less history is held; the data is still appended.
  - `bytes(&self) -> &[u8]`
  - The largest MPEG-1 Layer III main data is 1,405 bytes (1,441-byte frame − 4 − 32); 511 + 1,405 fits
    in `RESERVOIR_BYTES`.

- [ ] **Step 1: Failing tests:**
  - `starved_then_ok`: a new reservoir, `push_frame(5, &[1,2,3])` is `None`; then
    `push_frame(3, &[4,5])` returns a range whose bytes are `[1,2,3,4,5]`.
  - `zero_begin`: the range covers only the new bytes.
  - `history_capped_at_511`: after 30 pushes of 100 bytes, `push_frame(511, &x)` is `Some`, and its
    first byte is the byte pushed 511 bytes before `x`; `push_frame(512, &y)` is `None`.
  - `largest_frame_fits`: 511 bytes of history, then a 1,405-byte frame with `main_data_begin` 511,
    is `Some` with length 1,916.
  - `reset_starves`.
- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test reservoir`. Expected: FAIL.
- [ ] **Step 3: Implement** with one in-place move of the kept history per push. No allocation.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: bit reservoir"`.

### Task 4: Scalefactor band tables and scalefactors

**Files:**
- Create: `tools/gen_tables.py` (this task adds the `sfb` section), generated
  `src/tables/mod.rs`, `src/tables/sfb.rs`, `src/l3/scalefactors.rs`
- Test: `tests/scalefactors.rs`

**Interfaces:**
- Produces:
  - `tables::sfb::long(h: &Header) -> &'static [u16; 23]` (band starts, last = 576)
  - `tables::sfb::short(h: &Header) -> &'static [u16; 14]` (per-window band starts, last = 192)
  - In `l3::scalefactors`: `#[derive(Clone, Copy, Default)] struct Scalefactors { l: [u8; 22], s: [[u8; 3]; 13], preflag: bool, illegal_l: [u8; 22], illegal_s: [[u8; 3]; 13] }`
    - `illegal_*` is the illegal intensity position per band: 7 for MPEG-1, (2^slen − 1) for LSF.
  - `read_mpeg1(br: &mut BitReader, gc: &GranuleChannel, scfsi: &[bool; 4], gr: usize, prev: &Scalefactors) -> Scalefactors`
  - `read_lsf(br: &mut BitReader, gc: &GranuleChannel, intensity_right: bool) -> Scalefactors`
    (13818-3 2.4.3.2; sets `preflag` when `scalefac_compress` ≥ 500 on the non-intensity path)
- Table sources:
  - MPEG-1 long and short: `g_sf_band_indices` in `pdmp3.c`, cross-checked against minimp3.
  - MPEG-2 and 2.5: minimp3.
  - The LSF partition counts (`nr_of_sfb`): minimp3.

- [ ] **Step 1: Failing tests:**
  - `sfb_tables_shape`: for all 9 sample rates, `long` strictly increases from 0 to 576 and `short`
    from 0 to 192.
  - `mpeg1_44k_long`: equals
    `[0,4,8,12,16,20,24,30,36,44,52,62,74,90,110,134,162,196,238,288,342,418,576]`.
  - `mpeg1_44k_short`: equals `[0,4,8,12,16,22,30,40,52,66,84,106,136,192]`.
  - `pdmp3_and_minimp3_agree_mpeg1`: asserted inside `gen_tables.py`, which exits non-zero on
    disagreement.
  - `lsf_partitions_sum`: every long row sums to 21, every short row to 36, every mixed row to 33.
  - `mpeg1_long_roundtrip`: write slen1 = 3 for bands 0–10 and slen2 = 2 for bands 11–20
    (`scalefac_compress` 12) → read back equal.
  - `mpeg1_scfsi_reuses_granule0`: granule 1 with `scfsi[1]` set copies bands 6–10 from `prev` and
    reads nothing for them (the bit position advances by 0 for that group).
  - `mpeg1_short_and_mixed_roundtrip`.
  - `lsf_roundtrip_each_partition_row`.
  - `lsf_intensity_illegal_values`: for the right channel with intensity, `illegal_l[b]` is
    `(1 << slen) - 1` of the band's partition.
- [ ] **Step 2: Run** `python -P tools/gen_tables.py refs`, then
  `cargo test -p mp3nav-core --test scalefactors`. Expected: FAIL.
- [ ] **Step 3: Implement** the generator section (it emits Rust arrays and asserts the cross-checks)
  and `scalefactors.rs` (slen table and `pretab` from SPEC §4.2). Add `PROVENANCE.md` lines.
- [ ] **Step 4: Run** both commands. Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: scalefactor bands and scalefactors"`.

### Task 5: Huffman tables and spectral decoding

**Files:** Modify `tools/gen_tables.py` (adds the Huffman section from `g_huffman_table` and
`g_huffman_main` in `pdmp3.c`). Create the generated `src/tables/huffman.rs` and `src/l3/huffman.rs`.
Test: `tests/huffman.rs`.

**Interfaces:**
- Produces:
  - `tables::huffman::codes(table: u8) -> &'static [(u16 /* code */, u8 /* len */, u8 /* x */, u8 /* y */)]`
    (for tests and the encoder in tests)
  - `tables::huffman::linbits(table: u8) -> u8`
  - `tables::huffman::COUNT1_A: [(u8 /* code */, u8 /* len */, u8 /* vwxy */); 16]`
  - The runtime decoding structure is the implementer's choice.
  - `l3::huffman::decode(br: &mut BitReader, end: usize, gc: &GranuleChannel, h: &Header, is: &mut [i32; 576]) -> usize`
    - Decodes big_values pairs (regions from `tables::sfb::long`), then count1 quads (table A or B).
    - Never reads past bit `end`; zeroes every line not decoded.
    - Returns the index after the last line it decoded (≤ 576).

- [ ] **Step 1: Failing tests:**
  - `tables_prefix_free`: every table 0–31 except 4 and 14 is prefix-free, with Kraft sum ≤ 1.
  - `table1_codes`: `codes(1)` contains `(0b1,1,0,0)`, `(0b001,3,0,1)`, `(0b01,2,1,0)` and
    `(0b000,3,1,1)`.
  - `linbits_values`: tables 16–23 = 1,2,3,4,6,8,10,13; tables 24–31 = 4,5,6,7,8,9,11,13; tables
    0–15 = 0.
  - `count1_b_is_inverted_4bit`: the vwxy value v has the code `15 - v`, length 4.
  - `roundtrip_all_tables`: an encoder in the test, built from `codes()`, writes random pairs:
    - x, y up to 15 (with linbits escape values up to 15 + 2^linbits − 1), plus sign bits;
    - then count1 quads.
    For every table pair, for `big_values` 0, 1, 100 and 288, and for both count1 tables, `decode`
    reproduces the values, and `br.pos()` ends at the encoded length.
  - `huffman_stops_at_end_bit`: the same stream with `end` 7 bits short → no read past `end`, and
    the lines from the cut onwards are 0.
  - `regions_past_576_clamped`: `region0_count` 15 and `region1_count` 7 with `big_values` 288 → no
    panic; the returned value is ≤ 576.
- [ ] **Step 2: Run** `python -P tools/gen_tables.py refs`, then
  `cargo test -p mp3nav-core --test huffman`. Expected: FAIL.
- [ ] **Step 3: Implement**, following 11172-3 2.4.2.7 (regions, count1, linbits, sign) and Annex B.
  Add `PROVENANCE.md` lines.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: Huffman tables and spectral decoding"`.

### Task 6: Requantisation

**Files:** Create `src/l3/requant.rs`. Test: `tests/requant.rs`.

**Interfaces:**
- Produces:
  `l3::requant::requantize(is: &[i32; 576], end: usize, gc: &GranuleChannel, sf: &Scalefactors, h: &Header, xr: &mut [i32; 576])`
  - Q26 output, saturating; lines ≥ `end` are 0.
  - Formula: SPEC §4.2. Precision: SPEC §5.
  - Any |is|^(4/3) table is ≤ 4,096 bytes; larger values are computed.

- [ ] **Step 1: Failing tests:**
  - `matches_f64_model`: 20,000 random cases over |is| ≤ 8206, `global_gain` 0–255, `scalefac`
    0–15, `subblock_gain` 0–7, `scalefac_scale` and `preflag`, for long, short and mixed blocks.
    For each case whose exact |xr| ≤ 8, |fixed/2^26 − exact| ≤ 2^−22·max(1, |exact|).
  - `exact_small_values`: is = ±1 with `global_gain` 210 and no scalefactors → xr = ±(1 << 26).
  - `requant_saturates`: is = 8206 with `global_gain` 255 → `i32::MAX`; the negative case →
    `i32::MIN` (or −`i32::MAX`).
  - `zero_beyond_end`.
- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test requant`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: requantisation"`.

### Task 7: Stereo processing

**Files:** Create `src/l3/stereo.rs`. Test: `tests/stereo.rs`.

**Interfaces:**
- Produces:
  `l3::stereo::process(h: &Header, gc_right: &GranuleChannel, sf_right: &Scalefactors, xr: &mut [[i32; 576]; 2], end: [usize; 2])`
  - `mode_extension` bit 1 = MS, bit 0 = intensity, and only in `JointStereo`.
  - Formulas: SPEC §4.2; MPEG-1 and LSF intensity; long, short and mixed bands.
  - Precision: SPEC §5.

- [ ] **Step 1: Failing tests** (against f64 models of SPEC §4.2):
  - `ms_only`.
  - `mpeg1_intensity_each_position`: is_pos 0–6.
  - `mpeg1_illegal_position_7_falls_back`: to MS when MS is on, else plain.
  - `lsf_intensity_both_scales`: intensity_scale 0 and 1, is_pos 0–14.
  - `lsf_intensity_illegal_position`: is_pos == `illegal` → MS or plain; the left channel is never
    zeroed.
  - `intensity_starts_after_last_nonzero_right_line`.
  - `short_block_intensity_per_window`.
  - `top_band_takes_band_below_position` (SPEC §4.2 top band): long sfb 21 with the bound below sfb
    20 and sfb 20's is_pos = 2 → sfb 21 uses is_pos 2; sfb 20's is_pos = 7 → sfb 21 is not
    intensity-coded (MS when MS is on, else plain). The same for short sfb 12 from sfb 11 of the same
    window, and for LSF (sfb 20's illegal value).
  - `top_band_not_intensity_when_band_below_is_below_bound`: a non-zero right line in sfb 20 and
    none in sfb 21 → sfb 21 is not intensity-coded (MS when MS is on, else plain). The same per window
    for short sfb 11/12.
  Tolerance 16 Q26 units.
- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test stereo`. Expected: FAIL.
- [ ] **Step 3: Implement** (11172-3 2.4.3.4.9; 13818-3 LSF intensity).
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: MS and intensity stereo"`.

### Task 8: Hybrid filter bank (reorder, alias reduction, IMDCT, overlap, frequency inversion)

**Files:** Create `src/l3/hybrid.rs`. Test: `tests/hybrid.rs`.

**Interfaces:**
- Produces:
  `l3::hybrid::hybrid(xr: &mut [i32; 576], gc: &GranuleChannel, h: &Header, overlap: &mut [[i32; 18]; 32], out: &mut [[i32; 32]; 18])`
  - `out[t][sb]` is the Q26 subband sample for time slot t and subband sb, frequency inversion
    included.
  - `overlap` is per channel, zero-valid.
  - IMDCT-36 and IMDCT-12 use fast algorithms (not the direct 18×36 sum). Formulas: SPEC §4.2.

- [ ] **Step 1: Failing tests** against an f64 model in the test, written from SPEC §4.2:
  - `long_block_matches_model`: block type 0, random xr.
  - `start_short_stop_windows`.
  - `mixed_block`: the long part is not reordered, and alias reduction runs only between subbands
    0 and 1.
  - `overlap_all_block_type_pairs`: every ordered pair of granules with block types (0, 1, 2, 3,
    mixed) → the second granule's output matches the model.
  - `frequency_inversion`: odd subbands, odd slots negated.
  - `alias_coefficients`: cs and ca computed from c = −0.6 … −0.0037 match the model.
  Tolerance 16 Q26 units for every sample.
- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test hybrid`. Expected: FAIL.
- [ ] **Step 3: Implement** (11172-3 2.4.3.4.10, Annex A). Record the fast IMDCT method in
  `PROVENANCE.md`.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit**: `"l3: hybrid filter bank"`.

### Task 9: Polyphase synthesis

**Files:** Modify `tools/gen_tables.py` (adds the window section: `g_synth_dtbl` from `pdmp3.c`, ×65536,
each must be an integer within 1e−6). Create the generated `src/tables/window.rs` and `src/synth.rs`.
Test: `tests/synth.rs`.

**Interfaces:**
- Produces:
  - `tables::window::D: [i32; 512]` (Q16, exact)
  - `#[repr(C)] struct Synth` (zero-valid; one channel)
  - `Synth::reset(&mut self)`
  - `Synth::slot(&mut self, s: &[i32; 32], pcm: &mut [i16], stride: usize)`: writes `pcm[0]`,
    `pcm[stride]`, … `pcm[31 * stride]`
  - Fast DCT-32 (SPEC §4.2); the method goes in `PROVENANCE.md`.

- [ ] **Step 1: Failing tests:**
  - `window_symmetry`: `D[512 - i] == if i % 64 != 0 { -D[i] } else { D[i] }` for i = 1…511.
  - `window_peak`: `D[256] == 75038` (1.144989014 × 65536).
  - `matches_annex_a`: over 2,000 random slots, |S| ≤ 1.0, run through `slot` versus an f64 Annex A
    synthesis with the same D. RMS(output − exact·32768) ≤ 0.30 and max ≤ 0.6, where exact·32768 is
    unrounded (rounding alone gives about 0.289 and 0.5).
  - `stride_two_interleaves`.
  - `synth_saturates_not_wraps`: S = +8.0 in subband 0 for 20 slots → every sample in [−32768, 32767],
    with no sign flip between neighbouring saturated samples.
  - `reset_clears_history`.
- [ ] **Step 2: Run** `python -P tools/gen_tables.py refs`, then
  `cargo test -p mp3nav-core --test synth`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit**: `"synth: polyphase synthesis with fast DCT-32"`.

### Task 10: Decoder, host decode tool, end-to-end precision and damaged input

**Files:**
- Create: `src/decoder.rs`; `crates/mp3nav-core/examples/decode_raw.rs`
  (`decode_raw IN.mp3 OUT.raw` → interleaved s16le, plus one JSON stats line on stdout:
  `frames`, `bad`, `samples`, `channels`, `rate`)
- Create: `tools/precision.py`. Copy `reference()` and `compare()` verbatim from
  `C:\.Claude_Garmin\scripts\mp3_bench\run_bench.py`; the spec author wrote them, and they are
  relicensed here, so add a `PROVENANCE.md` line.
- Test: `tests/decoder.rs`, `tests/robustness.rs`

**Interfaces:**
- Consumes: Tasks 1–9.
- Produces:
  - `#[repr(C)] struct Decoder` (zero-valid; size ≤ 24,576), with `Decoder::new() -> Self` and
    `reset(&mut self)`
  - `#[derive(Clone, Copy, Debug, PartialEq, Eq)] struct FrameInfo { channels: u8, sample_rate: u32, bitrate: u32, layer: u8, version: u8 /* 0,1,2 */, crc_ok: Option<bool> }`
  - `enum DecodeError { Truncated, Bad, SmallBuffer }`
  - `struct Decode { used: usize, result: Result<(usize /* samples per channel */, FrameInfo), DecodeError> }`
  - `Decoder::decode_frame(&mut self, input: &[u8], pcm: &mut [i16]) -> Decode`
- `decode_frame` semantics: SPEC §6.
  - It finds the first frame at or after `input[0]`.
  - `Truncated` (used = bytes before the frame) when the frame does not fit.
  - Layer I/II frames → `Bad` (used = frame length) until plan 2.
  - Starved → `Bad`, with the main data still pushed into the reservoir.
  - `SmallBuffer` when `pcm.len() < samples × channels`.
  - `used` ≥ 1 except on `Truncated`.

- [ ] **Step 1: Failing tests** in `tests/decoder.rs`:
  - `size_within_budget`: `size_of::<Decoder>() <= 24_576`.
  - `zeroed_equals_new`: a `Box::<Decoder>::new_zeroed()` decoder gives the same PCM as
    `Decoder::new()` on `valid/m1_cbr128_stereo_tone.mp3`.
  - `decodes_every_layer3_fixture`: every frame of every Layer III valid fixture is `Ok`, except at
    most the first 2 per file (starved), with 1152 or 576 samples per channel.
  - `starts_mid_stream_recovers`: start at the 4th frame's offset → at most 2 `Bad`, then `Ok`. The
    same after `reset()` in mid-file.
  - `layer2_is_bad_for_now`.
  - `small_buffer`.
  - `truncated_last_frame`.
  - `part2_3_length_past_main_data_is_bad`: in frame 5 of `valid/m1_cbr128_stereo_tone.mp3`
    (unprotected), set granule 0 channel 0's `part2_3_length` to 4095 with `BitWriter` edits →
    `Bad`, and frame 6 still decodes.
- [ ] **Step 2: Failing tests** in `tests/robustness.rs`:
  - `malformed_corpus_terminates`: every file in `malformed/`, `fuzz/` and `cve/`, decoded in a loop
    that advances by `used`, ends within `len + 16` calls with no panic.
  - `mutation_terminates`: for each Layer III valid fixture, 200 mutants (xorshift64 seed
    `0x2545F4914F6CDD1D`, flipping 1–8 random bits each) decode to the end with no panic, and every
    `Ok` frame's PCM is a full frame.
  - `zero_gaps_between_frames` (SPEC §7): for each Layer III valid fixture, insert `(i + 1) % 3` zero
    bytes after frame i (frame i at the offsets a header walk of the clean file gives) → the PCM of the
    whole stream equals the clean stream's, sample for sample.
- [ ] **Step 3: Run** `cargo test -p mp3nav-core`. Expected: FAIL.
- [ ] **Step 4: Implement `Decoder` and `decode_raw`.** In `tools/precision.py`, build `decode_raw` in
  release and decode every Layer III valid fixture, every `container/` fixture and, if
  `MP3NAV_MUSIC` is set, the two music files. Compare each with FFmpeg. Print one line per file, then
  `PRECISION GATE PASS` or `FAIL`. Gates: RMS ≤ 0.31 LSB and max ≤ 2 LSB (T1, T2).
- [ ] **Step 5: Run** `cargo test -p mp3nav-core` and `python -P tools/precision.py`.
  Expected: every test PASS, then `PRECISION GATE PASS`.
- [ ] **Step 6: Commit**: `"decoder: Layer III frame decoder, precision and damaged-input tests"`.

### Task 11: C API, ARM build and ARM1176 gates

**Files:**
- Create: `crates/mp3nav-ffi/src/lib.rs`, `crates/mp3nav-ffi/include/mp3nav_rs_frame.h` (the SPEC §6
  declarations, verbatim)
- Create: `tools/arm/`. Copy these verbatim from `C:\.Claude_Garmin\scripts\mp3_bench\`, and add a
  `PROVENANCE.md` line:
  - `start.S`, `bench.ld`, `bench.h`, `bench_main.c`, `run_bench.py`;
  - `adapt_mp3nav.c`, renamed `adapt_frame_api.c`, with its include changed to `mp3nav_rs_frame.h`.
- Create: `tools/arm/build_arm.py`, `tools/arm/gates.py`

**Interfaces:**
- Consumes: `Decoder`, `FrameInfo`, `DecodeError` (Task 10).
- Produces: the C symbols of SPEC §6.
  - `mp3nav_frame_memsize()` = `size_of::<Decoder>()` rounded up to 8.
  - `mp3nav_frame_init` checks for null, 8-byte alignment and size, zeroes the memory with
    `ptr::write_bytes` and returns it. It never constructs a `Decoder` by value.
  - `mp3nav_frame_decode` maps `DecodeError` to the SPEC §6 codes, and argument errors to `ARG`.
- Produces: `build_arm.py OUT`. It builds the staticlib for both profiles (`release`; and `opt-level =
  "s"` as `release-size`) and links each with the harness. It writes `OUT/manifest.json` in the format
  `run_bench.py` reads (see that file's `main`), using the variant names `mp3nav_rs_O3` and
  `mp3nav_rs_s`.
- Produces: `gates.py RESULTS_DIR`. It reads `run_bench.py` outputs and prints each gate with its
  value, then `ARM GATES PASS` or `FAIL`.

- [ ] **Step 1: Copy the harness files and write** `build_arm.py` and `gates.py`, with these gates:
  - T3 ≤ 23.8 and T4 ≤ 28.2 (`music_*` files; skipped with a note if absent);
  - T5 ≤ 33.8;
  - T6 heap ≤ 24,576;
  - T7 stack ≤ 2,048;
  - T1/T2 on ARM: RMS ≤ 0.31, max ≤ 2;
  - ARM PCM identical to the host `decode_raw` PCM for every Layer III valid fixture;
  - `--check` runs: block count = per-instruction count, and 0 unaligned accesses;
  - SPEC §7 bounded work: for every file in `malformed/`, `fuzz/` and `cve/`,
    `max_call_instr ≤ 2_000_000 + 16 * file_len`. `run_bench.py` writes both fields for every file,
    including files without an FFmpeg reference (`no_reference: true`).
  - T8 reported.
- [ ] **Step 2: Run** `python -P tools/arm/build_arm.py target/arm` before the FFI exists.
  Expected: link FAIL (undefined `mp3nav_frame_init`).
- [ ] **Step 3: Implement** the FFI, with this panic handler:
```rust
unsafe extern "C" { fn mp3nav_rs_panic_is_reachable() -> !; }
#[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { unsafe { mp3nav_rs_panic_is_reachable() } }
```
- [ ] **Step 4: Run:**
  - `python -P tools/arm/build_arm.py target/arm`. Expected: both profiles link. Linking proves
    there is no panic path.
  - `run_bench.py target/arm/manifest.json mp3nav_rs_O3 target/arm/r_O3.json <Layer III fixtures + music>`.
  - The same with `--check` on `valid/m1_cbr128_stereo_tone.mp3` and
    `valid/m2_cbr64_22k_mono_sweep.mp3`.
  - The same on the `malformed/`, `fuzz/` and `cve/` files, into `target/arm/r_damaged.json`.
  - The same for `mp3nav_rs_s`.
  - `python -P tools/arm/gates.py target/arm`. Expected: `ARM GATES PASS`.
- [ ] **Step 5: Thumb caller check.** `build_arm.py --thumb-harness` compiles `bench_main.c` and the
  adapter with `-mthumb`. `gates.py` requires its PCM to equal the ARM-harness PCM on the 2 check
  files.
- [ ] **Step 6: Commit**: `"ffi: MP3Nav frame API, ARM1176 build and gates"`. Then update `README.md`
  with the measured T1–T8 values.
