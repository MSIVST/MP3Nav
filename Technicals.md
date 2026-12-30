# MP3Nav Technical Reference

Detailed architecture, ARM1176 benchmarks, C ABI contracts, hardening/fuzzing verification, and
build/gate commands for MP3Nav. For an overview and quick start, see [`README.md`](README.md).

---

## Status & Workspace Architecture (2026-12-30)

Plans 1 to 4 are complete, Plan 5 safe-Rust pass 2 (`5f30576`) is verified through ARM Gates Run 10
(`ARM GATES PASS`), SPEC 0.8 (`ha-pack-fixes`, 128 KiB first-frame search + VBRI tag frames) plus
clean-room extensions (Apple `iTunSMPB` gapless, `50/15 µs` & `CCITT J.17` de-emphasis with
force/off modes, mid-stream initial reservoir underflow muting, optional Stream PLC, Frame API
`mp3nav_frame_last_crc`, and opt-in caller-allocated sample-exact VBR indexing — **230/230** PASS on
every non-free-format, non-mp3PRO test in the 240-file HydrogenAudio suite, **96.25%** overall) are
on `main`, Plan 6 firmware builds run on the Garmin Fuji v4.10 hardware unit (`v45X` / `v45Y`), and
the standalone `mp3nav` CLI player lives in `crates/mp3nav-play`.

### Crates

- **`crates/mp3nav-core`:** `#![no_std]`, `#![forbid(unsafe_code)]`, zero floating point, zero heap
  allocation, zero mutable statics, zero dependencies. Decodes MPEG-1, 2, and 2.5 Layers I, II, and
  III. All-zero `Decoder` and `Stream` memory is valid freshly reset/closed state (SPEC §3).
- **`crates/mp3nav-ffi`:** C ABI staticlib exposing the stream API (`mp3nav.h`), frame API
  (`mp3nav_frame.h`), and run-on-stack wrappers (`mp3nav_onstack.h`), plus `mp3nav_rs*.h` forwarding
  headers for backward compatibility. The panic handler calls an intentionally undefined symbol
  (`mp3nav_rs_panic_is_reachable`), proving panic-free ARM1176/Thumb links at every build.
- **`crates/mp3nav-check`:** SPEC §7 test/fuzz oracles (`check_frame`, `check_stream`, `Settings`)
  verifying per-call rules, bounded `Work` invariants, read-pattern/window-size identity, seek
  independence, and re-open cleanliness.
- **`crates/mp3nav-play` (`mp3nav`):** zero-dependency desktop player and scriptable CLI decoder
  with `--info`/`--json`, stdin `-`, raw `s16le` PCM `-s`, WAV export `-w`, `--plc`, `--deemphasis`,
  plus Windows live WinMM playback, 7 real-time terminal visualizers, drag-and-drop, and `-R/--remote`.
- **`compat/pvmp3/`:** clean-room 4-function C99/C11 PacketVideo OpenCORE `pvmp3` compatibility shim
  over `mp3nav_frame.h`.

### Clean-Room Targets & Rule

Targets (measured on ARM1176 in Unicorn emulation, benchmark of 2026-12-02 in `spec/SPEC.md` §1):
- **Helix's** speed and memory.
- **minimp3's** precision (`0.289 LSB` RMS floor).
- **MP3Nav's** format coverage and damaged-input behaviour.

A feasibility probe (`../mp3nav-rs-probe`, not clean-room) showed that Rust matches GCC on ARM1176
at the same optimisation level and that a panic-free link can be proven. Decoder code in this
repository is written strictly from ISO standards and the public-domain sources named in
[`spec/SPEC.md`](spec/SPEC.md) §2; every table and algorithm is traced in
[`PROVENANCE.md`](PROVENANCE.md).

---

## Measured Benchmarks (ARM Gates Run 10, `5f30576`, + 2026-12-30 Extensions)

Instruction counts are measured in emulation (Unicorn, CPU model ARM1176), not real hardware cycles:
multiplies, loads with interlocks, and taken branches cost more than one cycle on the real core.
Build `mp3nav_rs_O3` uses profile `release`; `mp3nav_rs_s` uses profile `release-size`
(`opt-level = "s"`).

**Toolchains:**
- Host: `rustc 1.101.0` (`rust-toolchain.toml`, enabling stable `#[optimize(size)]` on cold paths).
- ARM: pinned `rustc 1.98.0-nightly` (`f28ac764c`, `2026-06-23`, LLVM 22.1.7) with `-Z build-std=core`
  for `armv6-none-eabi`, and Arm GNU Toolchain 14.2.Rel1 (`arm-none-eabi-gcc` 14.2.1 20241119).
  `build_arm.py` enforces the pinned nightly unless given `--any-nightly` and records both versions
  in `manifest.json`. Full Run 10 log: `target/arm/gates_run10.log` (`ARM GATES PASS`).

### Frame API (ARM Gates Run 10)

| # | Target (interim / final gate) | Measured (`O3` / `-s`) | Files | Result |
|---|---|---|---|---|
| T1 | RMS error vs FFmpeg float ≤ 0.31 LSB | **0.2900** worst (`m1_cbr192_joint_sweep`), both builds | 22: Layer III `valid/` (12), `container/` (8), 2 music excerpts | PASS |
| T2 | Worst sample error ≤ 2 LSB | **0.74** (`music_320k_stereo`), both builds | same 22 | PASS |
| T3 | 128 kbit/s music ≤ 23.8 / final 11.9 M instr/s | **13.11** (`-s`: **13.19**); Helix 11.9 | `music_128k_stereo.mp3` | PASS (interim) |
| T4 | 320 kbit/s music ≤ 28.2 / final 14.1 M instr/s | **15.41** (`-s`: **15.65**); Helix 14.1 | `music_320k_stereo.mp3` | PASS (interim) |
| T5 | Worst single frame ≤ 33.8 / final 16.9 M instr/s | **19.41** (`-s`: **21.58**; `music_320k_stereo`); Helix 16.9 | same 22 | PASS (interim) |
| T6 | Decoder state ≤ 24,576 B | **22,464 B** (`mp3nav_frame_memsize()`, post-extension; 22,440 B at Run 10) | every run | PASS |
| T7 | Peak stack ≤ 2,048 B / final 1,024 B | **1,352 B** (`-s`: **1,336 B**) across all 137 runs (normal music ≤ 1,232 / 1,256 B) | every run | PASS (interim) |
| T8 | Code + rodata (reported; final 40,960 B) | Post-extension: `-s` **61,328 B** (text 48,304, rodata 13,024), `O3` **67,560 B** (text 54,024, rodata 13,536); Run 10: `-s` 59,988 B, `O3` 65,848 B; 0 data, 0 bss | link map | reported |
| §7 | Bounded work: ≤ 2,000,000 + 16 × bytes | worst `pristine_mad_layer_III_layer3_3043`: **789,869** instr (`-s`: **835,229**), 7,147 B | `malformed/`, `fuzz/`, `cve/` (29 files) | PASS |
| L1/L2 | T1/T2 vs FFmpeg (no speed gate) | RMS **0.2907** (`l1_m25_11k_mono_128`), max **0.82** (`l2_m1_44k_stereo_192_loud`), both builds; 0 bad CRCs, 0 dropped frames, exact lengths | 42: 4 Layer II `valid/`, 29 `gen_l12`, 9 libtwolame | PASS |
| L1/L2 speed | Reported (cold L1/L2 paths `#[optimize(size)]`) | worst file **43.87** (`-s`: **46.31**), worst frame **48.28** (`-s`: **51.03**), `tl_44100_2ch_384k_dual.mp2` | same 42 | reported |
| §3 | Panic-free, 0 unaligned accesses, Thumb callers | all 8 ARM/Thumb variants link with panic probe; 0 unaligned accesses; ARM = host PCM (22/22 L3, 42/42 L1/L2); Thumb = ARM PCM | `--check` + Thumb runs | PASS |

### Stream API (ARM Gates Run 10 + 2026-12-30 Extensions)

Through `mp3nav_open_memory` (`mem` = `mp3nav_memsize(8192)` bytes) and `mp3nav_read(1152)` to the
end on the same ARM1176 harness (`run_bench.py --stream`). ARM PCM, open/end results, format,
duration, and skipped counts equal host `stream_dump` in both builds.

| # | Target | Measured (`O3` / `-s`) | Files | Result |
|---|---|---|---|---|
| Stream PCM | ARM = host (`stream_dump`) and host counts = FFmpeg (`stream_checks.py`) | **98 / 98** files, both builds (host `stream_checks.py`: 67/67) | 16 `valid/`, 8 `container/`, 1 `stream/`, 2 music, 42 L1/L2, 29 damaged | PASS |
| Seeks | Post-seek 4-read PCM, `tell`, and `skipped` = host `stream_dump --seek` | **40 / 40** seek checks, both builds | CBR + VBR + L2 + on-stack + Thumb + damaged + junk | PASS |
| Run on stack | `_onstack` (private 4,096-word stack, callbacks) = plain | **4 / 4** files, both builds (+ **2 / 2** Thumb); Garmin firmware harness **24 / 24** (`ONSTACK TEST OK`) | fixtures + Fuji v4.10 fw | PASS |
| T7, stream | ≤ 2,048 B per call | plain open/read/seek: **872 / 1,352 / 1,304 B** (`-s`: **848 / 1,328 / 1,312 B**); `--onstack` private: **1,328 B** (`fw` direct 1,304 B, private 1,328 B, task 152 B) | 107 runs + 24 fw runs | PASS |
| T7, main stack | ≤ 256 B under `--onstack` (library frames only) | open/read/seek **56 / 40 / 40 B**, both builds | 6 `--onstack` runs | PASS |
| §3 | 0 unaligned accesses; Thumb callers | 0 unaligned across all `--check` runs; Thumb plain & `--onstack` = ARM | check + Thumb runs | PASS |
| §6.1 Limits | Valid read ≤ 2M; open ≤ 2M + 16B; seek ≤ 44M + 16B (+ 1,024 per rejected candidate) | worst read **1,289,948** (`-s`: **1,361,939**); open **195,474** (`195,541`); seek **8,031,622** (`8,443,476`) | 76 runs | PASS |
| §7 | Damaged files bounded per call | **29 / 29** PASS; worst read **925,527** (`-s`: **971,298**), open **1,217,456** (`1,218,476`), seek **7,984,151** (`8,395,294`) | 29 damaged files | PASS |
| Junk slope | 8 junk kinds at 512 KiB & 2 MiB; slope ≤ 16 instr/B (+ candidate term) | **16 / 16** both APIs, both builds; stream `alt`/`desc` gated PASS: **11.8 / 11.0** (`-s`: **11.9 / 11.1**) instr/B, worst call **0.81 / 0.80** of limit | 16 junk inputs | PASS |
| Memory | `mp3nav_memsize(8192)` ≤ 38,312 B | **36,384 B** post-extension (36,352 B at Run 10; bump-allocated in caller `mem`) | target | PASS |
| Stream speed | Reported | **13.40** / **15.79** M instr/s on 128k / 320k (`-s`: **13.48** / **16.03**); stream layer adds ~0.3–0.4 M/s | 2 music excerpts | reported |
| Stream size | Reported (0 data, 0 bss) | Post-extension: `-s` **81,983 B** (text 68,928, rodata 13,055), `O3` **89,399 B** (text 75,832, rodata 13,567); Run 10: `-s` 75,731 B, `O3` 82,435 B | link map | reported |

### Plan 5 Speed & Size Progression (`O3` 128k / 320k / worst-frame M instr/s)

| Milestone | `O3` (128k / 320k / peak) | `-s` (128k / 320k / peak) | Peak Stack (`O3` / `-s`) |
|---|---|---|---|
| Plan 3 baseline | 22.97 / 27.77 / 32.38 | 32.51 / 39.03 / — | 1,872 / 1,932 B |
| Run 6 (`huffman::symbol` + `mulh` DCT) | 21.02 / 25.41 / 29.37 | — | 1,808 / 1,796 B |
| Run 7 (Plan 5 workstream 8) | 16.25 / 19.44 / 23.23 | — | — |
| Run 8 (32-bit synthesis window sums) | 16.13 / 19.32 / 23.11 | 26.62 / 30.99 / — | 1,720 / 1,844 B |
| Run 9 (`d85f3eb`, safe-Rust pass 1) | 15.10 / 17.28 / 21.45 | 23.56 / 26.13 / 33.73 | 1,840 / 1,820 B |
| **Run 10 (`5f30576`, safe-Rust pass 2)** | **13.11 / 15.41 / 19.41** | **13.19 / 15.65 / 21.58** | **1,352 / 1,336 B** |
| Helix reference (ARM asm) | 11.9 / 14.1 / 16.9 | — | 468 B |

Remaining safe-Rust gains across `mp3nav-core` are ≤ ~0.25 M/s; polyphase synthesis (`Synth::slot` +
`dct32`) accounts for 57.2% of instructions, and closing the final ~1.2 M/s to Helix requires
hand-scheduled ARMv5E assembly (`unsafe`), intentionally left out unless real hardware load demands
it.

---

## C API & Extension Internals

Canonical C headers live in `crates/mp3nav-ffi/include/`:
- `mp3nav.h` — Stream API (`mp3nav_open`, `mp3nav_open_memory`, `mp3nav_read`, `mp3nav_seek`,
  `mp3nav_build_index`, `mp3nav_seek_indexed`, `mp3nav_set_plc`, `mp3nav_set_deemphasis`, etc.).
- `mp3nav_frame.h` — Frame API (`mp3nav_frame_memsize`, `mp3nav_frame_init`, `mp3nav_frame_decode`,
  `mp3nav_frame_reset`, `mp3nav_frame_last_crc`, `mp3nav_frame_set_deemphasis`).
- `mp3nav_onstack.h` — Run-on-stack trampolines (`mp3nav_open_onstack`, `mp3nav_read_onstack`,
  `mp3nav_seek_onstack`, `mp3nav_frame_decode_onstack`).
- `mp3nav_rs.h`, `mp3nav_rs_frame.h`, `mp3nav_rs_onstack.h` — thin forwarding headers for backward
  compatibility.

SPEC §6 / §6.1 is the full behavioural contract:

- **Input window & source independence:** The stream reads through an input window inside caller
  `mem` (fixed state + `max(window, MP3NAV_MIN_WINDOW)` where `MP3NAV_MIN_WINDOW = 4,096`). Output
  is bit-identical for every window size, callback read chunking, or memory buffer. Any number of
  streams can run concurrently in independent `mem` blocks.
- **Open & ID3v2 `iTunSMPB` scanning:** Skips stacked ID3v2 tags while walking unsync-free
  ID3v2.2 (`COM`) / v2.3 & v2.4 (`COMM`) headers for Apple `iTunSMPB` comments (ISO-8859-1, UTF-8,
  UTF-16LE/BE with BOM or double BOM). Non-`COMM` frames and frames > 512 B (e.g., `APIC` artwork)
  are skipped via `Window::skip`, keeping compaction strictly bounded (`h < 512 << W`, so
  `moved ≤ B/7`, inside `Work::check`). Trailing ID3v1 and APEv2 tags are excluded, the first
  confirmed frame is located within 131,072 B (SPEC 0.8), and Xing/Info + LAME or VBRI tags are
  parsed.
- **Gapless trimming:** With a LAME extension, output spans `[D + 529, F * spf + 529 - P)`. When no
  LAME tag is present on a non-joined Layer III stream, `iTunSMPB` trims `[delay + 529, delay + 529
  + length)` and sets exact duration `length` (works on forward-only sources too). LAME takes
  precedence over `iTunSMPB`.
- **De-emphasis (`crates/mp3nav-core/src/deemphasis.rs`):** Matched-z Q30 first-order IIR filters
  for all 9 MPEG sample rates (8–48 kHz) with exact unit DC gain (`b0 + b1 + a1 = 2^30`) and Q15
  per-channel state for `50/15 µs` (IEC 60908) and `CCITT J.17` (ITU-T Rec. J.17, DC-normalised so
  `|H(ω)| ≤ 1`, never clipping). Defaults to `Auto` (`MP3NAV_DEEMPH_AUTO`), which is a single-branch
  no-op on `emphasis == 0` and reserved `2`; callers can override with `Off`, `Force5015`, or
  `ForceJ17` via `mp3nav_set_deemphasis` / `mp3nav_frame_set_deemphasis`.
- **Mid-stream initial reservoir underflow:** When a Layer III stream starts mid-stream with
  `main_data_begin > 0` before any frame has decoded (`seen_good == 0`), `Stream::step` emits
  frame-length digital silence instead of omitting the timeline slot (0 lost frames vs pristine
  twin; `seek(0)` repeats identically). `Decoder::decode_frame` keeps returning `DecodeError::Bad`
  per SPEC §6.
- **Optional PLC (`mp3nav_set_plc`, default off):** When enabled, the first dropped, incompatible,
  or cut-off frame ramps smoothly from `plc_last` to `0` over 256 samples (`>> 8`), consecutive
  dropped frames emit silence, and the next valid frame ramps in over 128 samples (`>> 7`).
- **Opt-in caller-allocated VBR index (`mp3nav_build_index` / `mp3nav_seek_indexed`):** Walks frame
  headers only (no decoding, zero heap allocation) into caller-provided `mp3nav_seek_entry[]`. When
  full, entries compact in place by power-of-2 stride (`frame_idx & mask == 0`), covering arbitrarily
  long files uniformly. Upgrades `mp3nav_duration` to exact, restores playback position, and
  `mp3nav_seek_indexed` binary-searches the table, walks headers to `target_frame - 10`, and runs a
  10-frame pre-roll for sample-exact VBR seeks.
- **Run on stack:** `mp3nav_*_onstack` executes on a caller-supplied private stack
  (`MP3NAV_ONSTACK_WORDS = 1,024` words = 4 KiB) via `run_on_stack(fn, arg, base, words)`
  (`tools/arm/start.S`, `.type %function` for Thumb interworking).
- **Bounded work (`docs/bounded-work.md`):** Up to 47 remembered zero-runs (≥ 64 B) enforce linear
  zero-run scanning (`scan ≤ 3B + 64C`, `moved ≤ 8B + W(F + 2)`).

---

## Drop-In `pvmp3` Compatibility Shim (`compat/pvmp3/`)

Standalone clean-room C99/C11 adapter over `mp3nav_frame.h` implementing `tPVMP3DecoderExternal`,
`ERROR_CODE`, and the 4 OpenCORE entry points (`pvmp3_decoderMemRequirements`, `pvmp3_InitDecoder`,
`pvmp3_framedecoder`, `pvmp3_resetDecoder`):

- **Size:** 938 B Thumb / 1,234 B ARM (`588 B` minimal with `SILENCE_ON_BAD=0`), 0 data, 0 bss;
  `_Static_assert`-verified 32-bit `tPVMP3DecoderExternal` ABI layout.
- **Behaviour:** Preserves trailing partial frames across refill boundaries by default
  (`MP3NAV_PVMP3_DROP_TRUNCATED=0`), emits frame-exact silence on reservoir-starved valid headers
  (`MP3NAV_PVMP3_SILENCE_ON_BAD=1`), and supports an embedded private stack via
  `MP3NAV_PVMP3_RUN_ON_STACK` / `MP3NAV_PVMP3_RUN_ON_STACK_EXTERN`.
- **Verification:** `python -P compat/pvmp3/verify.py` tests host direct (`memReq = 22,488 B`) +
  host on-stack (`memReq = 26,584 B`, 593 `run_on_stack` calls) across Layers I–III (whole + 512 B
  chunked refill, reset/silence, `OUTPUT_BUFFER_TOO_SMALL`, junk forward progress) plus 5/5 ARM1176
  panic-free links.

---

## Known Limitations

- **Frame API vs Stream API:** The raw Frame API (`mp3nav_frame.h`) has no tag parser or look-ahead;
  false syncs inside an ID3v2 tag with `main_data_begin == 0` can decode as bounded garbage, and
  Layer III frames with corrupted layer bits can parse as Layer I/II. Use the **Stream API**
  (`mp3nav.h`) whenever container handling and consecutive-header confirmation are wanted.
- **Non-zero junk between frames:** Drops the bit reservoir so frames referencing prior main data
  become `Bad` (clean short dropout instead of misaligned audio); enable `mp3nav_set_plc(s, 1)` on
  `Stream` for smooth ramp-down/silence/ramp-in concealment instead of omitted samples.
- **CRC:** Protected frames with a failing CRC are still decoded (ruling R26); callers can inspect
  status via `FrameInfo.crc_ok`, `Decoder::last_crc()`, or C `mp3nav_frame_last_crc(d)`.
- **Intentionally unsupported extensions:** Free-format bitrates (bitrate index 0) and proprietary
  mp3PRO SBR high-band extension. (Accounts for the remaining 3.75% of the 240-file HydrogenAudio
  suite: **230/240** at 100% PASS, 2 mp3PRO WARN, 8 free-format FAIL = **96.25%**.)
- **Default VBR seeks & forward-only sources:** Default `mp3nav_seek` estimates VBR offsets from
  Xing TOC or mean bitrate (use opt-in `mp3nav_build_index` + `mp3nav_seek_indexed` for sample-exact
  VBR seeking). Forward-only sources cannot seek and have unknown duration unless a Xing/VBRI frame
  count or `iTunSMPB` tag is present.
- **Hardware cycles:** ARM1176 speed numbers above are Unicorn instruction counts, not real cycles.
  `5f30576` runs smoothly on the Garmin Fuji v4.10 hardware unit (`v45X` / `v45Y`), though worst-case
  320 kbit/s playback during simultaneous map scroll / route recalculation has not yet been
  stress-tested on hardware.

---

## Fuzzing, Hardening & Replay Ledger

`fuzz/` is a standalone workspace run in WSL with nightly `cargo-fuzz`, libFuzzer, ASan, debug
assertions, and overflow checks (`frame` and `stream` targets + `mp3.dict`). Minimized reproducers
live in `fuzz/regress/{frame,stream}/` and replay on every `cargo test -p mp3nav-check`.

- **24 h campaign (`d4813c5`, 4 workers/target):** `frame` **35,075,326 execs** (cov 1,951),
  `stream` **4,418,167 execs** (cov 2,655), 0 crashes / timeouts / OOMs, full ARM replay PASS.
- **Pass-2 / unified head (`5f30576` / `254141f`, 2026-12-30):**
  - **2 h WSL2 libFuzzer + ASan campaign (6 workers/target):** `frame` 1 h = **2,667,968 execs**
    (cov 1,792, ft 12,689), `stream` 1 h = **693,349 execs** (cov 2,511, ft 16,241), 0 crashes / 0
    timeouts / 0 OOMs. Minimized corpus exported to `../mp3nav-rs-corpus`: **850** frame + **1,201**
    stream files (`2,051` total).
  - **Full ARM1176 Unicorn replay (`target/arm/replay_254141f.log` + `replay_254141f_rerun.log`):**
    **41,980 / 41,980 PASS** (`2,051` corpus + `8,189` malformed + `16` junk + `239` HydrogenAudio
    files × `O3`/`-s` × frame/stream; `30,440` unaligned-checked runs, 0 unaligned accesses, 0 T7
    stack violations, 0 §7 limit breaches, 100% bit-identical PCM / `tell` / post-seek `skipped` vs
    host).
- **Post-extension verification (`2f53737`, 2026-12-30):**
  - `tools/precision.py` (`PRECISION GATE PASS`: L3 0.2900 / L12 0.2907 LSB), `tools/stream_checks.py`
    (`STREAM GATE PASS`: 67/67), `tools/work_checks.py` with `MP3NAV_HA` (`WORK GATE PASS`),
    `tools/malformed_checks.py --ha` (`MALFORMED GATE PASS`: 8,189 malformed + 239 HA files),
    debug overflow-checked `check_files --both` over all 2,051 corpus files (0 failures),
    `compat/pvmp3/verify.py` (`ALL PVMP3 COMPAT CHECKS PASS`), `tools/arm/build_arm.py --thumb-harness`
    (8/8 panic-free links), `tools/fw/run_onstack_rs.py` (24/24 Garmin firmware tracks
    `ONSTACK TEST OK`, peak stack `1,304 / 1,328 / 152 B`), and 240-file HydrogenAudio audit
    (**230/230** non-free-format/non-mp3PRO PASS, **96.25%** projected overall).

---

## Build, Test & Gate Commands

```sh
# Build standalone CLI player / decoder
cargo build --locked --release -p mp3nav-play

# Host tests and strict Clippy
cargo test --locked --workspace --release
cargo clippy --locked -p mp3nav-core -p mp3nav-check -p mp3nav-play -- -D warnings
cargo clippy --locked -p mp3nav-ffi --tests -- -D warnings
cargo clippy --locked -p mp3nav-core --features work -- -D warnings

# Host precision, stream, bounded-work, malformed, and pvmp3 gates
python -P tools/precision.py                                   # T1, T2 vs FFmpeg (L1, L2, L3)
python -P tools/stream_checks.py                               # 67-file stream gate vs FFmpeg
python -P tools/work_checks.py                                 # Work invariants (MP3NAV_MUSIC, MP3NAV_HA)
python -P tools/malformed_checks.py --ha                       # 8,189 malformed + HydrogenAudio pack
python -P compat/pvmp3/verify.py                               # pvmp3 shim host (L1-L3) + ARM1176
python -P tools/fetch_refs.py refs                             # fetch pinned public-domain refs

# ARM1176 builds, gates, firmware harness, and replay
python -P tools/arm/build_arm.py target/arm --thumb-harness    # 8 ARM/Thumb panic-free links
python -P tools/arm/gates.py target/arm --require-music        # ARM1176 gates (after run_bench.py)
python -P tools/arm/replay.py target/arm --require-corpus --ha # full ARM1176 replay
python -P tools/fw/build_blob.py                               # Garmin stream harness blob
python -P tools/fw/run_onstack_rs.py <fw_all.bin>              # 24-track firmware on-stack test

# Fuzzing (WSL)
cargo test -p mp3nav-check
cargo run -p mp3nav-check --example check_files -- --both FILE...
wsl.exe bash -lc 'tools/fuzz/run.sh HEAD frame 600 4'
tools/fuzz/export.sh <frame|stream>
```
