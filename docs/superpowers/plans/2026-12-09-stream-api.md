# MP3Nav-RS Plan 3: Stream API Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add MP3Nav's stream API: open, read and seek over callbacks or memory, with tag skipping,
Xing/LAME gapless trimming, duration and TOC/CBR seek. It goes on top of the plan-1/2 frame decoder.
It ends when SPEC §9 row 3 holds.

**Architecture:**
- **Core building blocks (Task 1):** a new module `stream` in `mp3nav-core`:
  - a `Source` trait (read, length, seek) and a memory source;
  - a `Window` that compacts and refills a caller-provided byte slice;
  - parsers for ID3v2, trailing ID3v1/APEv2 tags and the Xing/Info + LAME tag.
- **Stream (Tasks 2–3):** a `#[repr(C)] Stream` holds the frame `Decoder`, a one-frame PCM buffer
  and the stream's counters. Every call also takes the window bytes and `&mut dyn Source`, so core
  stays `no_std` with no unsafe code and no heap.
- **C API (Task 4):** `mp3nav-ffi` lays a `Stream`, the source state and the window out in the
  caller's memory. It adapts the C callbacks to `Source` and adds the run-on-stack variants.
- **ARM (Task 5):** the ARM harness drives the stream through `mp3nav_open_memory` for the gates.

**Tech Stack:**
- Same as plans 1–2: Rust 2024 (stable host tests; nightly + `-Z build-std=core` for ARM), no crates.
- Python 3 with numpy and unicorn.
- FFmpeg as a black box (sample counts).
- Arm GNU Toolchain 14.2.

**Spec:** `spec/SPEC.md` version 0.5. Read §2 (clean-room rules), then §6.1, which gives every rule
and offset this plan relies on. Also read the stream items of §7 and §8, and §9 row 3.

## Global Constraints
- **Clean room (SPEC §2):**
  - Never open libMAD, Rockbox, MP3Nav `src/`, `vendor/` or its `tests/*.c`/`tests/*.py`, Helix,
    pvmp3, FFmpeg, mpg123, LAME, twolame or `C:\.Claude_MP3_Rockbox\mp3nav-rs-probe` source.
  - MP3Nav's fixtures and their `manifest.json` files may be read.
  - Every tag layout comes from SPEC §6.1. Add a `PROVENANCE.md` line for each.
- **Code rules (unchanged):**
  - `crates/mp3nav-core`: `#![no_std]`, `#![forbid(unsafe_code)]`, no dependencies, and no
    `f32`/`f64` outside tests and examples.
  - No local array larger than 256 bytes in library code.
  - All-zero `Decoder` and `Stream` are valid: a fresh decoder, and a closed stream.
  - No panic path: the ARM link proves it.
  - **Stream state:** only fixed-width integers, no `usize`, so host and ARM layouts agree. The one
    exception is the FFI source state, which holds pointers.
- **Sizes:**
  - `size_of::<Decoder>()` ≤ 24,576 (T6).
  - The FFI fixed part (`Stream` + source state + window length, rounded to 8) ≤ 30,112. A host
    check implies the ARM one, because host pointers are larger.
  - T7: ≤ 2,048 B of stack in every stream call (open, read, seek) on ARM, in both profiles.
- **Branch:** `plan3-stream-api`, stacked on `plan2-layers-1-2` (not merged).
- **Fixtures:** `MP3NAV_FIXTURES` (default `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures`):
  - "valid" = `valid/*.mp3` except `ff_*` (16 files);
  - "container" = `container/*.mp3` (8 files), with `ffmpeg_samples` in `container/manifest.json`;
  - "stream" = `stream/lame_cbr128_crc.mp3`, with `stream/manifest.json`;
  - "L12 set" = `precision.l12_set()` (42 files; `precision.l12_files()` generates them).
- **Values the tests pin** (read from the fixtures with SPEC §6.1's offsets):

  | Fixture | Tag | F | B | D | P | Samples |
  |---|---|---|---|---|---|---|
  | `lame_cbr128_stereo`, `id3v23_cbr128`, `id3v1_cbr128` | Info | 78 | 33,017 | 576 | 1,080 | 88,200 |
  | `lame_vbr2_joint`, `id3v24_art_footer_vbr2_v1` | Xing | 78 | 27,902 | 576 | 1,080 | 88,200 |
  | `lame_v5_mono_22k` (spf 576) | Xing | 79 | 7,231 | 576 | 828 | 44,100 |
  | `stream/lame_cbr128_crc` (protected; tag at the no-CRC offset, frame + 36) | Info | 40 | 17,135 | 576 | 1,404 | 44,100 |
  | `lame_t_cbr160`, `id3v23x2_t_cbr160_v1` | none | — | — | — | — | 89,856 (78 frames) |

  All tagged ones have a TOC and the LAME extension; the tag sits at frame + 36 (stereo) or + 13 (mono LSF).
- **Commits:** licence `MIT OR Apache-2.0`. Every commit message ends with:
  ```
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Claude-Session: https://claude.ai/code/session_015k5jny64seVgkR4uB3JLtN
  ```
- **Commands:**
  - Host tests: `cargo test -p mp3nav-core`, `cargo test --workspace`.
  - Precision gate (unchanged): `python -P tools/precision.py`.
  - Stream gate (Task 2): `python -P tools/stream_checks.py`.
  - ARM: `python -P tools/arm/build_arm.py target/arm --thumb-harness`, the runs listed in
    `tools/arm/gates.py`'s docstring, then `python -P tools/arm/gates.py target/arm --require-music`.
- **No regression:** every plan-1/2 test and gate still passes, with the frame API's output unchanged.

## Review Focus
Inputs and conditions the spec implies that a person using this software will meet. Each has a
test in the task named:
- A forward-only source with the minimum window on `container/id3v24_art_footer_vbr2_v1.mp3` (a
  200 KB ID3v2 tag full of sync words): the tag is read and discarded, and the output equals the
  seekable decode. Task 2, `id3_and_ape_tags_are_skipped`.
- A read capacity smaller than a frame (1, 7) or larger (4,096): the concatenated output is
  identical. Task 2, `input_paths_are_identical`.
- Input that ends inside a zero gap, or in the middle of a frame: `read` returns 0 from then on,
  and the cut frame is counted once. Task 2, `stream_end_cases`.
- A seek to exactly the duration, past it, or to the last sample. Task 3, `seek_clamps_and_ends`.
- An LSF stream whose start trim spans two frames (`lame_v5_mono_22k`: 1,105 > 576 samples),
  straight and after `seek(0)`. Task 2, `stream_pcm_equals_frame_decoder_trimmed`, and Task 3,
  `seek_zero_replays_exactly`.

---

### Task 1: Stream building blocks: source, window, tags, Xing/LAME, header compatibility

**Files:**
- Create: `crates/mp3nav-core/src/stream/mod.rs` (`pub mod source; pub mod window; pub mod tags; pub mod xing;`)
- Create: `crates/mp3nav-core/src/stream/{source,window,tags,xing}.rs`
- Modify: `crates/mp3nav-core/src/lib.rs` (`pub mod stream;`), `crates/mp3nav-core/src/header.rs` (`compatible`)
- Test: `crates/mp3nav-core/tests/stream_parts.rs`
- Modify: `PROVENANCE.md` (ID3v2, ID3v1, APEv2, Xing/Info, LAME extension: source "SPEC §6.1")

**Interfaces:**
- Produces:
  ```rust
  // stream::source
  pub trait Source {
      /// Copies the next bytes into the front of `buf`; returns how many (0 = end of input).
      fn read(&mut self, buf: &mut [u8]) -> usize;
      /// Length from the stream base; `None` for a forward-only source.
      fn len(&self) -> Option<u64>;
      /// Moves to `pos` from the stream base; false on failure (always false when forward-only).
      fn seek(&mut self, pos: u64) -> bool;
  }
  pub struct MemorySource<'a> { /* data, pos */ }
  impl<'a> MemorySource<'a> { pub fn new(data: &'a [u8]) -> Self; }   // seekable, len = data.len()
  // stream::window — bookkeeping only; the bytes are a separate &mut [u8] passed to every call
  #[repr(C)] #[derive(Clone, Copy, Debug, Default)]
  pub struct Window { /* u64 source offset of buf[0], u32 start/end, u8 eof, u64 limit (0 = none) */ }
  impl Window {
      pub fn reset_at(&mut self, pos: u64);                          // empty, next byte = pos
      pub fn fill(&mut self, buf: &mut [u8], src: &mut dyn Source);  // compact, read until full or end
      pub fn data<'b>(&self, buf: &'b [u8]) -> &'b [u8];             // unread bytes, capped at the limit
      pub fn consume(&mut self, n: usize);
      pub fn pos(&self) -> u64;                                      // source offset of data()[0]
      pub fn set_limit(&mut self, end: Option<u64>);                 // audio range end
      pub fn at_end(&self) -> bool;                                  // nothing unread and no more input
      pub fn skip(&mut self, n: u64, buf: &mut [u8], src: &mut dyn Source) -> bool; // by seek, else read and discard
  }
  // stream::tags
  pub fn id3v2_len(b: &[u8]) -> Option<u64>;               // b: >= 10 bytes at the tag start
  pub fn trailing_tags_len(tail: &[u8], file_len: u64) -> u64; // tail: the last min(file_len, 160) bytes
  // stream::xing
  #[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct Xing { pub vbr: bool, pub frames: u32, pub bytes: u32, pub has_toc: bool,
                    pub toc: [u8; 100], pub lame: bool, pub delay: u16, pub padding: u16 } // 0 = absent
  pub fn parse(frame: &[u8], h: &Header) -> Option<Xing>;   // frame: the whole first frame
  // header
  pub fn compatible(a: &Header, b: &Header) -> bool;       // version, layer, sample_rate, channels()
  ```
- `Xing` and `Window` must be all-zero valid, so `Stream` can hold them.

- [ ] **Step 1: Write the failing tests** in `tests/stream_parts.rs`:
  - `memory_source_reads_and_seeks`: over bytes 0..10, a 4-byte read gives `[0,1,2,3]` and `len() == Some(10)`. `seek(8)` then read gives `[8,9]`; the next read gives 0. `seek(11)` is false.
  - `window_delivers_the_same_bytes_for_any_split`:
    - Data: 20,000 seeded pseudo-random bytes.
    - Sources: one that returns 1 byte per read, one that returns ragged sizes (cycle 1, 7, 3, 4,096, 2), and `MemorySource`.
    - Buffer: 4,096 bytes. Consume varying amounts (cycle 1, 417, 4,096, 13) and refill when short.
    - The concatenated consumed bytes equal the data for every source.
  - `window_limit_caps_data`: after `set_limit(Some(100))`, `data()` never reaches past offset 100. `at_end()` holds after consuming up to 100.
  - `window_skip_by_seek_and_by_read`: `skip(5_000)` puts `pos()` at 5,000 on `MemorySource` and on a forward-only wrapper, and the next bytes are data[5000..].
  - `id3v2_len_values`:
    - `ID3 04 00 00 00 00 02 01` gives 10 + 257 = 267; with flag byte 0x10 it gives 277.
    - Version bytes 2, 3 and 4 are accepted.
    - Version 5 or 0xFF, a size byte ≥ 0x80, or `ID2` give `None`.
  - `trailing_tags_len_values`:
    - ID3v1 only: 128.
    - APEv2 footer with size 100, no header: 100; with the header flag: 132.
    - APEv2 (size 100) followed by ID3v1: 228.
    - Neither: 0.
    - A size larger than the file is capped at `file_len`.
  - `xing_fields_of_fixtures`: `parse` on the first frame (after `id3v2_len`) gives the Global Constraints table's vbr, F, B, D and P for `lame_cbr128_stereo`, `lame_vbr2_joint`, `lame_v5_mono_22k` and `stream/lame_cbr128_crc`, with `has_toc` and `lame` true. It gives `None` for `lame_t_cbr160`.
  - `xing_at_crc_offset`: take `lame_cbr128_stereo`'s first frame, mark it protected (clear bit 0 of byte 1), and shift the bytes from offset 4 two places later (2 CRC bytes inserted, the last 2 dropped). The same fields parse.
  - `xing_fields_outside_frame_are_absent`:
    - With the frame slice cut inside the TOC, `has_toc` and `lame` are false and F and B still parse.
    - With F = 0, frames is 0.
  - `xing_encoder_ids`: with `LAME` replaced by `Lavf` or `Lavc`, `lame` is true; with `XXXX` it is false.
  - `compatible_headers`:
    - true for the same header, and across bitrate, padding and stereo/joint changes;
    - false when version, layer, sample rate or channel count differ.

- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test stream_parts`. Expected: it fails to compile (no `stream` module).
- [ ] **Step 3: Implement the modules** to SPEC §6.1 (open steps 1, 2 and 4) and the interfaces above.
  - No panic on any input: offsets are checked, and slices come from `get`.
  - `Window::fill` asks the source only for the free space.
- [ ] **Step 4: Run** `cargo test -p mp3nav-core` and `cargo test --workspace`. Expected: all pass, no warnings.
- [ ] **Step 5: Commit** `stream: source, window, tag and Xing/LAME parsers`.

---

### Task 2: Stream open and read, `stream_dump` and the FFmpeg sample-count gate

**Files:**
- Modify: `crates/mp3nav-core/src/stream/mod.rs` (`Stream`, `StreamError`)
- Modify: `crates/mp3nav-core/src/decoder.rs` (`pub fn drop_reservoir(&mut self)`: drops only the bit reservoir)
- Create: `crates/mp3nav-core/examples/stream_dump.rs`, `crates/mp3nav-core/tests/stream.rs`, `tools/stream_checks.py`
- Modify: `crates/mp3nav-core/tests/common/mod.rs` (shared test sources, fixture walk), `PROVENANCE.md`

**Interfaces:**
- Consumes: Task 1's `Source`, `MemorySource`, `Window`, `tags`, `xing`, `header::compatible`;
  `Decoder::decode_frame`, `Decoder::reset`.
- Produces:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum StreamError { Format, Unsupported, Decode, Arg }   // C: -1, -2, -3, -4
  #[repr(C)]
  pub struct Stream { /* Decoder, pcm: [i16; 2304], Window, Xing, counters */ }  // Default = all zero = closed
  impl Stream {
      pub const MIN_WINDOW: usize = 4096;
      pub fn open(&mut self, win: &mut [u8], src: &mut dyn Source) -> Result<(), StreamError>;
      /// Samples per channel written to `pcm` (interleaved; capacity = pcm.len() / channels), 0 at the end.
      pub fn read(&mut self, win: &mut [u8], src: &mut dyn Source, pcm: &mut [i16]) -> Result<usize, StreamError>;
      pub fn channels(&self) -> u8;
      pub fn rate(&self) -> u32;
      pub fn duration(&self) -> Option<u64>;
      pub fn duration_exact(&self) -> bool;
      pub fn tell(&self) -> u64;
      pub fn skipped_frames(&self) -> u32;
  }
  ```
  - The caller passes the same window bytes and source to every call.
  - `win.len()` < `MIN_WINDOW` → `Arg`.
  - On a closed stream, `read` → `Arg` and the accessors return zeros (`duration` `None`).
  - After `Decode`, `read` keeps returning `Decode`.
- **`stream_dump`:** `cargo run --release --example stream_dump -- IN OUT.pcm [--window N] [--reads whole|one|ragged] [--forward] [--capacity N]`.
  - Writes s16le interleaved PCM.
  - Prints one JSON line: `{"open":0,"channels":2,"rate":44100,"duration":88200,"exact":1,"samples":88200,"skipped":0,"end":0}`.
  - `open` and `end` (the last `read` result) use the C values. `duration` is −1 when unknown.

**Decisions (from SPEC §6.1):**
- Every byte the decoder sees comes from `Window::data`.
- **The stream locates each frame itself:** `header::find_frame` on `Window::data`, then the
  compatibility check, plus confirmation when SPEC §6.1 requires it. It then calls `decode_frame`
  at the frame's first byte, so the decoder never meets a candidate the stream rejected.
  - Bytes the stream skips before a frame drop the reservoir (`drop_reservoir()`) when any of them
    is non-zero, as `decode_frame` would (SPEC §7).
  - Zero bytes keep the reservoir. That is what makes the zero-gap case pass.
- The confirmation look-ahead fills the window first when the frame plus the next header is not
  all in it.
- **Frames that are not decoded:**
  - The tag frame is consumed without decoding.
  - An incompatible frame is consumed, `drop_reservoir()` is called, and it is counted.
  - A frame cut off by the end of the input or of the audio range is counted; `read` then ends.
- Each `read` returns samples of at most one frame. Output passes through `Stream::pcm`, so the
  gapless trim and small capacities are handled in one place.
- **Bitrate scan:** walk the headers with `Window::skip` and `fill`, then `seek` and `reset_at` back
  to the first audio frame. Forward-only sources skip the scan.
- The 65,536-byte first-frame limit counts the bytes skipped after the ID3v2 tags.

- [ ] **Step 1: Write the failing tests** in `tests/stream.rs`. They use helpers in `tests/common`: `MemorySource` plus wrappers for 1-byte reads, ragged reads (cycle 1, 7, 3, 4,096, 2) and forward-only, and `stream_all(data, window, reads, forward, capacity) -> Out { open, channels, rate, duration, exact, pcm, skipped }`.
  - `container_counts_match_manifest`: for every container and stream fixture:
    - the sample count equals `ffmpeg_samples`;
    - tagged files have `duration == Some(count)` and `exact`;
    - the two `_t_` files are not exact, and their duration is within one frame (1,152) of the count.
  - `stream_pcm_equals_frame_decoder_trimmed`: for every valid, container and stream fixture, the stream PCM equals the reference, where:
    - the reference is the frame decoder run with `decode_frame` from the first audio frame to the audio range end;
    - the reference is sliced by SPEC §6.1's gapless rule, using the table's D, P and F;
    - this covers the LSF trim across two frames in `lame_v5_mono_22k`.
  - `input_paths_are_identical`: for every valid, container and stream fixture, PCM, count and `skipped_frames` are identical across:
    - windows 4,096, 8,192 and 65,536;
    - whole, one-byte and ragged reads;
    - seekable and forward-only sources;
    - capacities 1, 7, 1,152 and 4,096.
    Forward-only `duration` is `Some` only for the tagged files.
  - `zero_gaps_give_clean_output` (SPEC §8): for every valid fixture, insert (i + 1) % 3 zero bytes after frame i (walk frames with `parse_header`). PCM, count and `skipped_frames` equal the clean file's.
  - `crc_tag_case`: `stream/lame_cbr128_crc` gives 44,100 samples, `duration == Some(44_100)` and `exact`.
  - `joined_files_case`: `lame_vbr2_joint` joined to itself:
    - gives 179,759 samples = (2 × 78 + 1) × 1,152 − 1,105, and `exact` is false;
    - `pcm[..88_200 × 2]` equals the single file's output, and so does the stereo slice starting at sample (78 + 1) × 1,152;
    - forward-only gives exactly the single file's 88,200 samples.
  - `id3_and_ape_tags_are_skipped`:
    - `lame_cbr128_stereo` with two stacked ID3v2 tags in front (v2.3, then v2.4 with the footer flag) and an APEv2 tag (with header) plus ID3v1 at the end gives the bare file's output and duration.
    - `id3v24_art_footer_vbr2_v1` forward-only with a 4,096 window gives 88,200 samples, `skipped_frames == 0`, and PCM equal to the seekable decode.
  - `incompatible_frames_are_skipped`: insert `l2_m1_192_stereo_sweep`'s third frame (Layer II, 44.1 kHz stereo) between frames 20 and 21 of `m1_cbr128_stereo_tone`. Then:
    - `skipped_frames` = s ≥ 1;
    - the count is the clean count − (s − 1) × 1,152;
    - the PCM before the insertion is unchanged.
  - `false_sync_after_junk_is_rejected`: insert 64 bytes `FF FB 90 64` + 60 × `0x55` between frames 10 and 11 of `m1_cbr128_stereo_tone`. Then:
    - the first 10 frames' PCM is unchanged;
    - the count is the clean count − s × 1,152, with s = `skipped_frames` ≤ 2;
    - no frame is decoded from the fake header.
  - `stream_end_cases`:
    - the last frame of `m1_cbr128_stereo_tone` cut in half gives the clean count − 1,152 and `skipped_frames == 1`;
    - 3 trailing zero bytes give the clean output;
    - after the end, 5 more `read`s each return 0.
  - `open_errors`:
    - Empty input → `Format`.
    - 70,000 bytes of 0x55 → `Format`.
    - A 4,095-byte window → `Arg`.
    - `read` on a closed stream → `Arg`.
    - One valid frame alone → `Ok`, with its samples.
  - `stream_size`: `size_of::<Stream>()` ≤ 30,000.

- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test stream`. Expected: it fails to compile (no `Stream`).
- [ ] **Step 3: Implement `Stream::open`, `read` and the accessors** to SPEC §6.1 (Open, Read, Duration, `tell`). Add `Decoder::drop_reservoir`.
- [ ] **Step 4: Write `examples/stream_dump.rs`** with the options above.
- [ ] **Step 5: Write `tools/stream_checks.py`.**
  - It builds `stream_dump`, and generates the L12 set with `precision.l12_files()`.
  - For every valid (non-`ff_`), container and stream fixture and every L12 file, it compares the stream's sample count with FFmpeg's output length (`ffmpeg -v error -i F -f s16le -`, bytes ÷ (2 × channels)).
  - It prints one line per file and ends with `STREAM GATE PASS` or `STREAM GATE FAIL`. An empty set or a missing file FAILS.
- [ ] **Step 6: Run** `cargo test --workspace`, `python -P tools/stream_checks.py` and `python -P tools/precision.py`. Expected: all pass. The stream gate covers 16 + 8 + 1 + 42 = 67 files.
- [ ] **Step 7: Commit** `stream: open and read with tags, gapless trim and duration`.

---

### Task 3: Seek and damaged input

**Files:**
- Modify: `crates/mp3nav-core/src/stream/mod.rs` (`Stream::seek`)
- Modify: `crates/mp3nav-core/examples/stream_dump.rs` (`--seek SAMPLE`: seek after open, then read to the end)
- Test: `crates/mp3nav-core/tests/stream_seek.rs`
- Modify: `PROVENANCE.md` (the seek byte maps: SPEC §6.1)

**Interfaces:**
- Consumes: Task 2's `Stream`.
- Produces:
  `pub fn seek(&mut self, win: &mut [u8], src: &mut dyn Source, sample: u64) -> Result<(), StreamError>;`
  - `Unsupported` on a forward-only source.
  - `Decode` when the source fails; it is sticky.
  - `Arg` on a closed stream.

- [ ] **Step 1: Write the failing tests** in `tests/stream_seek.rs`. "full" means the stream's output without a seek.
  - `seek_zero_replays_exactly`: for every valid, container and stream fixture, read half the output, `seek(0)`, then read to the end. The result equals full, and `skipped_frames` is unchanged.
  - `cbr_seeks_are_sample_exact`:
    - Files: every container file with an `Info` tag or no tag, and every valid fixture named `*cbr*` or `l2_*`.
    - Targets: 1, spf − 1, spf, 10 × spf + 3, half the duration, and duration − 1.
    - After `seek(t)`, `tell() == t`, and the output equals `full[t..]` bit for bit.
    - `skipped_frames` stays 0.
  - `vbr_seeks_land_within_one_frame`:
    - Files: `lame_vbr2_joint`, `lame_v5_mono_22k`, `id3v24_art_footer_vbr2_v1`, `m1_vbr2_joint_noise` and `m1_vbr5_mono_clicks`.
    - Targets: half and three quarters of the duration.
    - The first 2,048 samples after the seek equal `full[t + e..]` for some e ∈ {−spf, 0, +spf}.
  - `seek_clamps_and_ends`:
    - On an exact-duration file, `seek(duration)` and `seek(duration + 10_000)` give `tell() == duration`, and the next `read` returns 0.
    - `seek(duration − 1)` then `read` gives 1 sample.
  - `seek_on_forward_only_is_unsupported`: the seek returns `Unsupported`. The next reads continue as if no seek was asked.
  - `seek_failure_is_sticky`: with a source whose `seek` fails after open, `seek` returns `Decode`. Then `read` and `seek` both return `Decode`.
  - `joined_file_seeks`: on `lame_vbr2_joint` joined to itself:
    - `seek(0)` replays all 179,759 samples;
    - `seek(100_000)` lands within one frame, as in the VBR test.
  - `stream_damage_terminates` (SPEC §7):
    - Corpus: every valid and container fixture, and every `malformed/`, `fuzz/` and `cve/` file.
    - Variants: the file itself, 41 truncations (lengths evenly spaced), and 64 seeded corruptions of 1–8 random bytes each.
    - Each is opened seekable and forward-only, with a 4,096 window, and read to the end with capacity 1,152.
    - A read loop bound of (file bytes + 64) calls must not be reached.
    - Seekable variants also `seek` to 0, half the duration and past the end, reading 10 calls after each.
    - No panic. Every result is `Ok` or a `StreamError`.
  - `garbage_xing_fields_are_safe`: in `lame_vbr2_joint`, set F and B to 0xFFFFFFFF, the TOC descending, and D and P to 4,095. Open, read to the end and seek to 5 targets. Each terminates without panic, and the output count is at most the frame count × 1,152.

- [ ] **Step 2: Run** `cargo test -p mp3nav-core --test stream_seek`. Expected: it fails to compile (no `seek`).
- [ ] **Step 3: Implement `Stream::seek`** to SPEC §6.1 (Seek):
  - the TOC or constant byte map;
  - pre-roll from map(max(0, t − 10 × spf));
  - the landing index k;
  - `Decoder::reset`, then decode and discard up to t;
  - `tell`.
  Pre-roll drops are not counted.
- [ ] **Step 4: Add `--seek` to `stream_dump`.**
- [ ] **Step 5: Run** `cargo test --workspace` and `python -P tools/stream_checks.py`. Expected: all pass.
  - If a VBR target misses by more than one frame, report the file and the offset found. Do not widen the test.
- [ ] **Step 6: Commit** `stream: seek with TOC or CBR byte map and pre-roll`.

---

### Task 4: C API for the stream and the run-on-stack variants

**Files:**
- Create: `crates/mp3nav-ffi/src/stream.rs` (the stream C API and its tests)
- Modify: `crates/mp3nav-ffi/src/lib.rs` (`mod stream;` and `mp3nav_frame_decode_onstack`)
- Create: `crates/mp3nav-ffi/include/mp3nav_rs.h`, `crates/mp3nav-ffi/include/mp3nav_rs_onstack.h`
- Modify: `crates/mp3nav-ffi/include/mp3nav_rs_frame.h` (include `mp3nav_rs_onstack.h`; declare `mp3nav_frame_decode_onstack`)

**Interfaces:**
- Consumes: Tasks 2–3's `Stream` API; `Source`.
- Produces: every function, type and constant of SPEC §6.1, plus `mp3nav_frame_decode_onstack`. Names, types and values are exactly as there.

**Decisions:**
- **Memory layout:** `mem` = `#[repr(C)] StreamMem { stream: Stream, src: SrcState, window_len: u32 }`,
  then the window. FIXED = `size_of::<StreamMem>().next_multiple_of(8)`, and
  `mp3nav_memsize(w)` = FIXED + max(w, 4,096).next_multiple_of(8). The `mp3nav_stream *` points at
  `StreamMem`. The memory is zeroed before `open`.
- **`SrcState`:**
  - Callbacks: the datasource, a copy of the 4 callback pointers, `base` (tell at open) and the length (or none).
  - Memory: the pointer, the length and the position.
- A `Source` adapter is built from it on each call.
- **Callback length at open:**
  - When `seek`, `tell` and `tell() ≥ 0` are all available: `seek(0, SEEK_END)`, `tell`, then `seek(base, SEEK_SET)`.
  - If the first seek or tell fails, the source is forward-only; it is still put back when possible.
  - If the put-back fails → `ERR_DECODE`.
  - `Source::seek(pos)` is `seek(base + pos, SEEK_SET) == 0`.
  - The read callback is called as `read(buf, 1, n, ds)`.
- **Run on stack:** each `_onstack` function fills a `#[repr(C)]` job (the arguments and a result
  slot) and calls `ros(run_job, &mut job, stack, words)`. `run_job` dispatches to the plain call and
  writes the result. A null `ros` → `ERR_ARG` (`MP3NAV_FRAME_ARG` for the frame call).
- **Null and argument rules:** exactly SPEC §6.1 (Arguments).

- [ ] **Step 1: Write the failing tests** in `stream.rs` (`#[cfg(test)]`). The callbacks are Rust `extern "C"` functions over a cursor on a `Vec<u8>`.
  - `memsize_values`:
    - `mp3nav_memsize(0) == mp3nav_memsize(4096) == FIXED + 4096`;
    - `mp3nav_memsize(4097) == FIXED + 4104`;
    - `mp3nav_memsize(8192) == FIXED + 8192`;
    - FIXED ≤ 30,112.
  - `open_rejects_bad_arguments`: each of these returns `ERR_ARG` and leaves `*out` at a sentinel:
    - null `out`, `mem`, `cb` or `cb->read`;
    - `mem` + 4 (misaligned);
    - `memsize(4096)` − 8;
    - `open_memory` with null data and len > 0.
  - `c_api_matches_core`: for every valid and container fixture, through seekable callbacks and through `open_memory`:
    - PCM, channels, rate, duration, `duration_exact` and `skipped_frames` equal the core `Stream`'s;
    - one `mp3nav_seek` to half the duration matches the core's seek output too.
  - `forward_only_callbacks`: with a null `seek`, `mp3nav_seek` returns `ERR_UNSUP`, `mp3nav_duration` is −1 on `lame_t_cbr160`, and the PCM is unchanged.
  - `failing_seek_callback_is_sticky`: with a seek callback that fails after open, `mp3nav_seek` returns `ERR_DECODE`, then `mp3nav_read` returns `ERR_DECODE`.
  - `null_stream_and_bad_read_arguments`:
    - With a null stream, every accessor gives its SPEC value and `close` does nothing.
    - `read` with a null `pcm` or `capacity` 0 → `ERR_ARG`.
  - `onstack_variants_match`: with a test `ros` that records its arguments and calls `fn(arg)`:
    - `open_onstack`, `read_onstack`, `seek_onstack` and `mp3nav_frame_decode_onstack` return what the plain calls return, with identical PCM;
    - `ros` is called once per call, with the given stack and words;
    - a null `ros` gives `ERR_ARG`.
  - Record mutation evidence: swap channels and rate in the adapter, watch `c_api_matches_core` fail, then restore.
- [ ] **Step 2: Run** `cargo test -p mp3nav-ffi`. Expected: compile failure.
- [ ] **Step 3: Implement** `stream.rs`, the frame `_onstack` call and the headers. All `unsafe` stays in `mp3nav-ffi`, with a `// SAFETY:` line on each block.
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: all pass, no warnings.
- [ ] **Step 5: Commit** `ffi: stream C API and run-on-stack variants`.

---

### Task 5: ARM gates for the stream, README and PROVENANCE

**Files:**
- Create: `tools/arm/adapt_stream_api.c` (harness: open_memory, read loop, seeks, on-stack runs)
- Modify:
  - `tools/arm/start.S` (`run_on_stack`, ARM state: save sp, set sp = (base + 4 × words) & ~7, call fn(arg), restore sp; `.type %function`)
  - `tools/arm/bench_main.c`, `tools/arm/build_arm.py`, `tools/arm/run_bench.py`, `tools/arm/gates.py`
  - `README.md`, `PROVENANCE.md`

**Interfaces:**
- Consumes: Task 4's C API and `stream_dump` (`--seek`) for the host PCM.
- Produces: new run JSONs and gates. Each is listed in `gates.py`'s docstring as a command.

**Decisions:**
- **`run_bench.py --stream`:** each file goes through `mp3nav_open_memory` (`mp3nav_memsize(MP3NAV_DEFAULT_WINDOW)` bytes) and `mp3nav_read(MAX_FRAME)` to the end. Per call it records:
  - the instructions, for open and each read;
  - peak stack, painted;
  - `mp3nav_skipped_frames` after the call;
  - the PCM.
  Each run also records `mp3nav_memsize(8192)`.
- **`--seek T,...`:** seeks to each target in turn after open, and records each seek's instructions and stack, plus the PCM of 4 reads after each seek.
- **`--onstack`:** uses the `_onstack` variants on a private 4,096-word region. It records the peak use of the private stack and of the main stack separately.
- **`--check`** (stream): the plan-1 per-access hook, which flags unaligned accesses.
- **Runs, both profiles:**
  - the stream on valid, container, stream and L12 files;
  - CBR seeks (3 targets) on `lame_cbr128_stereo`, `lame_t_cbr160` and `l2_m1_192_stereo_sweep`;
  - `--check` on 4 files (first 4,096 B);
  - `--onstack` on 4 files;
  - the damaged corpus (`malformed/`, `fuzz/`, `cve/`) through the stream;
  - the Thumb harness on 2 files.

- [ ] **Step 1: Implement** the adapter, `run_on_stack` and the runner modes. Run each mode on one file and show the output.
- [ ] **Step 2: Add the stream gates to `gates.py`.** Each can FAIL, and an empty set FAILS.
  - **PCM:** the ARM stream PCM equals `stream_dump`'s host PCM on every file, in both profiles. Seek runs equal `stream_dump --seek`. On-stack and Thumb runs equal the plain runs.
  - **T7:** open, read and seek each ≤ 2,048 B in every run. In `--onstack` runs the private stack is ≤ 2,048 B and the main stack ≤ 256 B.
  - **Unaligned:** 0 accesses in the `--check` runs.
  - **Bounded work (SPEC §6.1 Limits):**
    - valid files: every read ≤ 2,000,000 instructions;
    - every open ≤ 2,000,000 + 16 × file bytes;
    - every seek ≤ 22,000,000;
    - damaged runs: every file ends without a fault, and every read ≤ 2,000,000 × (1 + frames it skipped) + 16 × file bytes.
  - **Memory:** `mp3nav_memsize(8192)` ≤ 38,312.
  - **T8:** reported.
  - **No regression:** all plan-1 and plan-2 gates unchanged.
- [ ] **Step 3: Run** `python -P tools/precision.py`, `python -P tools/stream_checks.py`, the ARM builds, the runs and `python -P tools/arm/gates.py target/arm --require-music`. Expected: `PRECISION GATE PASS`, `STREAM GATE PASS`, `ARM GATES PASS`.
  - If T7 fails for a stream call, stop and report each function's frame size (static, from the disassembly). Do not optimise the decoder.
- [ ] **Step 4: Update `README.md`.**
  - The stream API: usage, how input arrives, the gapless and seek behaviour, and the limits.
  - Measured numbers: stack per call, memsize, T8 before and after, and the stream's instructions per audio second (info).
  - Remove the "no stream API" limitation.
- [ ] **Step 5: Add `PROVENANCE.md` rows** for the harness additions.
- [ ] **Step 6: Commit** `arm: stream gates; README for plan 3`.
