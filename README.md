# MP3Nav

A clean-room MPEG audio (Layers I, II, III) decoder and CLI player in Rust for bare-metal ARM1176
firmware and portable C/Rust hosts, replacing PacketVideo OpenCORE `pvmp3` and legacy GPL decoders.
Licence: MIT OR Apache-2.0.

**Status (2026-12-30):** Plans 1 to 4 are complete, Plan 5 safe-Rust pass 2 (`5f30576`) is verified
through ARM Gates Run 10 (`ARM GATES PASS`), SPEC 0.8 (`ha-pack-fixes`, 128 KiB first-frame search +
VBRI tag frames) plus clean-room extensions (Apple `iTunSMPB` gapless, 50/15 µs & CCITT J.17
de-emphasis with force/off modes, mid-stream initial reservoir underflow muting, optional Stream PLC,
Frame API `mp3nav_frame_last_crc`, and opt-in caller-allocated sample-exact VBR indexing — **230/230**
PASS on every non-free-format, non-mp3PRO test in the 240-file HydrogenAudio suite, **96.25%** overall)
are on `main`, Plan 6 firmware builds run on the Garmin Fuji v4.10 hardware unit (`v45X` / `v45Y`),
and the standalone `mp3nav` CLI player lives in `crates/mp3nav-play`.

- **Decoder core (`crates/mp3nav-core`):** `#![no_std]`, `#![forbid(unsafe_code)]`, zero floating
  point, zero heap allocation, zero mutable statics, zero dependencies. Decodes MPEG-1, 2 and 2.5
  Layers I, II and III.
- **C ABI (`crates/mp3nav-ffi`):** stream API (`mp3nav.h`), frame API (`mp3nav_frame.h`), and
  run-on-stack wrappers (`mp3nav_onstack.h`), plus `mp3nav_rs*.h` forwarding headers for backward
  compatibility. Panic-free ARM1176/Thumb links are proven at every build
  (`mp3nav_rs_panic_is_reachable` undefined check).
- **Drop-in `pvmp3` shim (`compat/pvmp3/`):** clean-room 4-function C99/C11 adapter
  (`pvmp3_decoderMemRequirements`, `pvmp3_InitDecoder`, `pvmp3_framedecoder`, `pvmp3_resetDecoder`),
  under 1 KiB Thumb / 1.24 KiB ARM (588 B minimal), verified on host x64 and ARM1176 (ARM & Thumb,
  direct & on-stack).
- **CLI player & decoder (`crates/mp3nav-play` -> `mp3nav`):** zero-dependency desktop player and
  scriptable CLI decoder with `--info`/`--json`, stdin `-`, raw `s16le` PCM `-s`, WAV export `-w`,
  plus Windows live WinMM playback, 7 real-time terminal visualizers, drag-and-drop, and `-R/--remote`.
- **Hardening, fuzzing & ARM1176 soak:** bounded zero-run scan + `Work` invariants
  (`docs/bounded-work.md`), 8,189 generated malformed files + 239 HydrogenAudio files passing
  `malformed_checks.py --ha`, 24 h WSL libFuzzer+ASan campaign clean on `d4813c5` (35.08M frame /
  4.42M stream execs, 0 crashes), 2 h WSL libFuzzer+ASan campaign clean on `254141f` (`5f30576`
  decoder: 2,667,968 frame + 693,349 stream execs, 0 crashes / 0 timeouts / 0 OOMs), and full
  ARM1176 Unicorn replay PASS across all 41,980 runs (2,051 minimized corpus + 8,189 malformed +
  16 junk + 239 HA files × `O3`/`-s` × frame/stream, 30,440 unaligned-checked, 0 failures).

| Document | Content |
|---|---|
| `spec/SPEC.md` | Targets (precision, speed, memory, formats, damaged input), clean-room rules, normative references, C interface, verification (SPEC 0.8) |
| `HANDOFF.md` | Current project status, verification ledger, optimization log, and remaining work |
| `PROVENANCE.md` | Clean-room provenance of every table, algorithm, and tool |
| `compat/pvmp3/README.md` | Drop-in PacketVideo `pvmp3` C compatibility shim integration guide |
| `crates/mp3nav-play/README.md` | Standalone `mp3nav` CLI player and decoder guide |
| `docs/bounded-work.md` | Formal scan/compaction work bounds and invariants |
| `docs/superpowers/plans/` | Implementation plans 1–6 (Layer III, Layers I–II, Stream API, Hardening, Speed/Size, Firmware) |

Targets, measured on ARM1176 in emulation:
- Helix's speed and memory.
- minimp3's precision.
- MP3Nav's format coverage and damaged-input behaviour.

The measurements behind them are in the benchmark of 2026-12-02 (see `spec/SPEC.md` §1). A feasibility
probe (`../mp3nav-rs-probe`, not clean-room) showed that Rust matches GCC on ARM1176 at the same
optimisation level, and that a panic-free link can be proven.

**Clean-room rule:** decoder code is written only from the ISO standards and the public-domain
sources named in `spec/SPEC.md` §2. Read §2 before contributing.

## Measured (ARM Gates Run 10, `5f30576`, 2026-12-26)

Instruction counts in emulation (Unicorn, CPU model ARM1176), not hardware cycles: multiplies, loads
with interlocks and taken branches cost more than one cycle on the real core. Build `mp3nav_rs_O3`
(profile `release`) unless noted; `mp3nav_rs_s` is profile `release-size` (opt-level `"s"`).
Toolchains: host `rustc 1.101.0` (`rust-toolchain.toml`, enabling stable `#[optimize(size)]` on cold
paths); ARM `rustc 1.98.0-nightly` (`f28ac764c`, commit-date `2026-06-23`, LLVM 22.1.7) with
`-Z build-std=core` for `armv6-none-eabi`, and Arm GNU Toolchain 14.2.Rel1 (`arm-none-eabi-gcc`
14.2.1 20241119). `build_arm.py` enforces the pinned nightly unless given `--any-nightly`, and
records both versions in `manifest.json`. Full log: `target/arm/gates_run10.log` (`ARM GATES PASS`).

### Frame API

| # | Target (interim / final gate) | Measured (`O3` / `-s`) | Files | Result |
|---|---|---|---|---|
| T1 | RMS error vs FFmpeg float ≤ 0.31 LSB | **0.2900** worst (`m1_cbr192_joint_sweep`), both builds | 22: Layer III `valid/` (12), `container/` (8), 2 music excerpts | PASS |
| T2 | Worst sample error ≤ 2 LSB | **0.74** (`music_320k_stereo`), both builds | same 22 | PASS |
| T3 | 128 kbit/s music ≤ 23.8 / final 11.9 M instr/s | **13.11** (`-s`: **13.19**); Helix 11.9 | `music_128k_stereo.mp3` | PASS (interim) |
| T4 | 320 kbit/s music ≤ 28.2 / final 14.1 M instr/s | **15.41** (`-s`: **15.65**); Helix 14.1 | `music_320k_stereo.mp3` | PASS (interim) |
| T5 | Worst single frame ≤ 33.8 / final 16.9 M instr/s | **19.41** (`-s`: **21.58**; `music_320k_stereo`); Helix 16.9 | same 22 | PASS (interim) |
| T6 | Decoder state ≤ 24,576 B | **22,440 B** (`mp3nav_frame_memsize()`) | every run (137 per build) | PASS |
| T7 | Peak stack ≤ 2,048 B / final 1,024 B | **1,352 B** (`-s`: **1,336 B**) across all 137 runs (normal music ≤ 1,232 / 1,256 B) | every run (137 per build) | PASS (interim) |
| T8 | Code + rodata (reported; final 40,960 B) | `-s` frame: **59,988 B** (text 47,180, rodata 12,808); `O3` frame: **65,848 B** (text 52,528, rodata 13,320); 0 data, 0 bss | link map | reported |
| §7 | Bounded work: ≤ 2,000,000 + 16 × bytes | worst `pristine_mad_layer_III_layer3_3043`: **789,869** instr (`-s`: **835,229**), 7,147 B | `malformed/`, `fuzz/`, `cve/` (29 files) | PASS |
| L1/L2 | T1/T2 vs FFmpeg (no speed gate) | RMS **0.2907** (`l1_m25_11k_mono_128`), max **0.82** (`l2_m1_44k_stereo_192_loud`), both builds; 0 bad CRCs, 0 dropped frames, exact lengths | 42: 4 Layer II `valid/`, 29 `gen_l12`, 9 libtwolame | PASS |
| L1/L2 speed | Reported (cold L1/L2 paths `#[optimize(size)]`) | worst file **43.87** (`-s`: **46.31**), worst frame **48.28** (`-s`: **51.03**), `tl_44100_2ch_384k_dual.mp2` | same 42 | reported |
| §3 | Panic-free, 0 unaligned accesses, Thumb callers | all 8 ARM/Thumb variants link with panic probe; 0 unaligned accesses; ARM = host PCM (22/22 L3, 42/42 L1/L2); Thumb = ARM PCM | `--check` + Thumb runs | PASS |

### Stream API

Through `mp3nav_open_memory` (`mem` = `mp3nav_memsize(8192)` bytes) and `mp3nav_read(1152)` to the
end on the same ARM1176 harness (`run_bench.py --stream`). ARM PCM, open/end results, format,
duration, and skipped counts equal host `stream_dump` in both builds.

| # | Target | Measured (`O3` / `-s`) | Files | Result |
|---|---|---|---|---|
| Stream PCM | ARM = host (`stream_dump`) and host counts = FFmpeg (`stream_checks.py`) | **98 / 98** files, both builds (host `stream_checks.py`: 67/67) | 16 `valid/`, 8 `container/`, 1 `stream/`, 2 music, 42 L1/L2, 29 damaged | PASS |
| Seeks | Post-seek 4-read PCM, `tell`, and `skipped` = host `stream_dump --seek` | **40 / 40** seek checks, both builds | CBR + VBR + L2 + on-stack + Thumb + damaged + junk | PASS |
| Run on stack | `_onstack` (private 4,096-word stack, callbacks) = plain | **4 / 4** files, both builds (+ **2 / 2** Thumb) | `lame_cbr128`, `lame_vbr2`, `m2_cbr64`, `l2_m1_192` | PASS |
| T7, stream | ≤ 2,048 B per call | plain open/read/seek: **872 / 1,352 / 1,304 B** (`-s`: **848 / 1,328 / 1,312 B**); `--onstack` private: **896 / 1,232 / 1,320 B** (`-s`: **872 / 1,264 / 1,328 B**) | 107 runs per build | PASS |
| T7, main stack | ≤ 256 B under `--onstack` (library frames only) | open/read/seek **56 / 40 / 40 B**, both builds | 6 `--onstack` runs | PASS |
| §3 | 0 unaligned accesses; Thumb callers | 0 unaligned across 4 `--check` runs; Thumb plain & `--onstack` = ARM | 4 check + 4 Thumb runs | PASS |
| §6.1 Limits | Valid read ≤ 2M; open ≤ 2M + 16B; seek ≤ 44M + 16B (+ 1,024 per rejected candidate) | worst read **1,289,948** (`-s`: **1,361,939**); open **195,474** (`195,541`); seek **8,031,622** (`8,443,476`) | 76 runs | PASS |
| §7 | Damaged files bounded per call | **29 / 29** PASS; worst read **925,527** (`-s`: **971,298**), open **1,217,456** (`1,218,476`), seek **7,984,151** (`8,395,294`) | 29 damaged files | PASS |
| Junk slope | 8 junk kinds at 512 KiB & 2 MiB; slope ≤ 16 instr/B (+ candidate term) | **16 / 16** both APIs, both builds; stream `alt`/`desc` gated PASS: **11.8 / 11.0** (`-s`: **11.9 / 11.1**) instr/B, worst call **0.81 / 0.80** of limit | 16 junk inputs | PASS |
| Memory | `mp3nav_memsize(8192)` ≤ 38,312 B | **36,352 B** (bump-allocated in caller `mem`) | target | PASS |
| Stream speed | Reported | **13.40** / **15.79** M instr/s on 128k / 320k (`-s`: **13.48** / **16.03**); stream layer adds ~0.3–0.4 M/s | 2 music excerpts | reported |
| Stream size | Reported (0 data, 0 bss) | `-s`: **75,731 B** (text 62,912, rodata 12,819); `O3`: **82,435 B** (text 69,104, rodata 13,331) | link map | reported |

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
hand-scheduled ARMv5E assembly (`unsafe`), intentionally left out unless real hardware load demands it.

## Stream API

`crates/mp3nav-ffi/include/mp3nav.h` declares the stream API, `mp3nav_frame.h` the frame API, and
`mp3nav_onstack.h` the run-on-stack variants (`mp3nav_rs.h`, `mp3nav_rs_frame.h`, and
`mp3nav_rs_onstack.h` remain as forwarding headers). SPEC §6.1 is the contract.

```c
#include "mp3nav.h"

mp3nav_stream *s;
void *mem = malloc(mp3nav_memsize(MP3NAV_DEFAULT_WINDOW));         /* 8-aligned */
if (mp3nav_open_memory(&s, mem, mp3nav_memsize(MP3NAV_DEFAULT_WINDOW), data, len) != MP3NAV_OK)
    return;                                  /* or mp3nav_open(&s, mem, size, datasource, &callbacks) */
short pcm[MP3NAV_MAX_FRAME * 2];             /* interleaved; capacity counts samples per channel */
int n;
while ((n = mp3nav_read(s, pcm, MP3NAV_MAX_FRAME)) > 0)
    play(pcm, n, mp3nav_channels(s), mp3nav_rate(s));
mp3nav_seek(s, mp3nav_rate(s) * 30LL);       /* output samples; mp3nav_tell() is the position */
mp3nav_close(s);                             /* frees nothing: all state is in mem */
```

- **How input arrives:** the stream reads through an input window inside `mem` (the fixed part of
  `mp3nav_memsize()` plus the window, at least `MP3NAV_MIN_WINDOW` = 4,096 bytes), by `read`
  callbacks of any size or from memory. The output is identical for every window size, callback split,
  or memory buffer. A source with `seek` and `tell` is seekable; without them it is forward-only
  (`mp3nav_seek` returns `MP3NAV_ERR_UNSUP`). Any number of streams can be open concurrently, each
  in its own `mem`.
- **Open:** skips ID3v2 tags (scanning unsync-free ID3v2.2/2.3/2.4 `COM`/`COMM` frames for Apple
  `iTunSMPB` gapless metadata), excludes trailing ID3v1 and APEv2 tags, finds the first confirmed frame
  within 131,072 bytes (SPEC 0.8), and reads Xing/Info + LAME extensions or VBRI tag frames.
- **Gapless:** with a LAME extension, output starts at decoded sample `D + 529` and (with frame count
  `F`) ends before `F * spf + 529 - P`. When no LAME tag is present on a non-joined Layer III stream,
  Apple `iTunSMPB` (`delay + 529`, exact `length`) provides sample-exact gapless trim and exact
  duration (works on forward-only sources too). `mp3nav_duration()` is exact
  (`mp3nav_duration_exact() == 1`) when `F`, `iTunSMPB`, or `mp3nav_build_index` is present and the
  file is not concatenated; otherwise estimated from bitrate, or `-1` on forward-only sources without `F`.
- **De-emphasis:** supports `50/15 µs` and `CCITT J.17` integer Q30 IIR de-emphasis (zero cost when
  header emphasis is `0` or reserved `2`). Defaults to `Auto` (`MP3NAV_DEEMPH_AUTO`); callers can force
  `Off`, `50/15 µs`, or `CCITT J.17` via `mp3nav_set_deemphasis` / `mp3nav_frame_set_deemphasis`.
- **Seek & opt-in VBR index:** `mp3nav_seek(s, 0)` restores open state and repeats output exactly. CBR
  seeks are sample-exact; default VBR seeks use the Xing TOC or mean bitrate. For sample-exact seeking
  on any seekable VBR file (including tagless VBR) with zero heap allocation, pass a caller-allocated
  `mp3nav_seek_entry[]` buffer to `mp3nav_build_index()` and seek via `mp3nav_seek_indexed()`.
- **Damaged input & optional PLC:** mid-stream cuts starting with initial Layer III bit-reservoir
  underflow emit clean silence for the starved leading frames (0 frames lost). Mid-stream dropped frames
  are skipped and counted (`mp3nav_skipped_frames`); enabling optional packet-loss concealment
  (`mp3nav_set_plc(s, 1)`, default off) replaces dropped/incompatible/cut frames with a smooth
  256-sample ramp-down + silence and 128-sample ramp-in on recovery. Zero bytes between frames are
  skipped silently; non-zero junk drops the bit reservoir.
- **Run on stack:** `mp3nav_open_onstack`, `mp3nav_read_onstack`, `mp3nav_seek_onstack`, and
  `mp3nav_frame_decode_onstack` run on a caller-supplied private stack (`MP3NAV_ONSTACK_WORDS` = 1,024
  words = 4 KiB) via `run_on_stack(fn, arg, base, words)` (`tools/arm/start.S` provides an ARM
  implementation marked `.type %function` for Thumb interworking).
- **Bounded work (`docs/bounded-work.md`):** up to 47 remembered zero-runs (≥ 64 B) guarantee linear
  zero-run scanning; every call meets SPEC §6.1 / §7 bounds.

## Drop-In `pvmp3` Compatibility Shim (`compat/pvmp3/`)

For legacy hosts built around PacketVideo OpenCORE `pvmp3`, `compat/pvmp3/` provides a standalone,
clean-room C99/C11 adapter over `mp3nav_frame.h` exposing `tPVMP3DecoderExternal`, `ERROR_CODE`,
and the 4 drop-in entry points (`pvmp3_decoderMemRequirements`, `pvmp3_InitDecoder`,
`pvmp3_framedecoder`, `pvmp3_resetDecoder`):

- **Compact & zero-alloc:** 938 B Thumb / 1,234 B ARM (588 B minimal with `SILENCE_ON_BAD=0`), 0 data,
  0 bss; `_Static_assert`-verified 32-bit `tPVMP3DecoderExternal` layout.
- **Streaming-safe & configurable:** preserves trailing partial frames across refill boundaries by
  default (`MP3NAV_PVMP3_DROP_TRUNCATED=0`), emits frame-exact silence on reservoir-starved valid
  headers (`MP3NAV_PVMP3_SILENCE_ON_BAD=1`), and optionally embeds a private stack via
  `MP3NAV_PVMP3_RUN_ON_STACK` / `MP3NAV_PVMP3_RUN_ON_STACK_EXTERN` for tiny-stack RTOS tasks.
- **Drop-in upgrades over stock `pvmp3`:** decodes Layers I & II in addition to Layer III, immune to
  stock `pvmp3`'s 48 kHz short-block scratch overflow, ~0.290 LSB Annex A precision, and guaranteed
  forward progress on corrupt input.

See `compat/pvmp3/README.md` for build flags and run `python -P compat/pvmp3/verify.py` to test on
both host (Layers I–III, whole + 512 B chunked refill, reset/silence, smallbuf, junk) and ARM1176.

## Known limitations

- **Frame API vs Stream API:** the raw Frame API (`mp3nav_frame.h`) has no tag parser or look-ahead;
  false syncs inside an ID3v2 tag with `main_data_begin == 0` can decode as bounded garbage, and
  Layer III frames with corrupted layer bits can parse as Layer I/II. Use the **Stream API**
  (`mp3nav.h`) for files, buffers, and streaming hosts; reserve the Frame API + `compat/pvmp3/` for
  frame-only hosts that already demux frames externally (e.g. Garmin `pvmp3`, MP4/RTP/MPEG-TS).
- **Non-zero junk between frames:** drops the bit reservoir so frames referencing prior main data
  become `Bad` (clean short dropout instead of misaligned audio); enable `mp3nav_set_plc(s, 1)` on
  `Stream` for smooth ramp-down/silence/ramp-in concealment instead of omitted samples.
- **CRC:** protected frames with a failing CRC are still decoded (ruling R26); callers can inspect the
  status via `FrameInfo.crc_ok`, `Decoder::last_crc()`, or C `mp3nav_frame_last_crc(d)` (`1` = OK,
  `0` = mismatch, `-1` = unprotected/reset).
- **Unsupported legacy/proprietary extensions (intentional):** free-format bitrates (bitrate index 0)
  and proprietary mp3PRO SBR high-band extension. (Accounts for the remaining 3.75% on the 240-file
  HydrogenAudio matrix: **230/240** at 100% PASS, 2 mp3PRO WARN, 8 free-format FAIL = **96.25%**.)
- **Default VBR seeks & forward-only sources:** default `mp3nav_seek` estimates VBR offsets from Xing
  TOC or mean bitrate (use opt-in `mp3nav_build_index` + `mp3nav_seek_indexed` for sample-exact VBR
  seeking with zero heap allocation). Forward-only sources cannot seek and have unknown duration unless
  a Xing/VBRI frame count or `iTunSMPB` tag is present.
- **Hardware cycles:** speed numbers above are Unicorn ARM1176 instruction counts, not real cycles.
  `5f30576` runs smoothly on the Garmin Fuji v4.10 unit (`v45X` / `v45Y`), though worst-case
  320 kbit/s playback during simultaneous map scroll / route recalculation has not yet been stress-tested
  on hardware.

## Commands

```
cargo build --locked --release -p mp3nav-play    # standalone `mp3nav` CLI player / decoder
cargo test --locked --workspace                  # host unit, integration, FFI, check, and player tests
cargo clippy --locked -p mp3nav-core --lib -- -D warnings
cargo clippy --locked -p mp3nav-check --lib -- -D warnings
cargo clippy --locked -p mp3nav-play --all-targets -- -D warnings
cargo clippy --locked --release -p mp3nav-ffi -- -D warnings
python -P tools/precision.py                     # host precision gate (T1, T2) vs FFmpeg (L1, L2, L3)
python -P tools/stream_checks.py                 # host stream gate vs FFmpeg (67 files, Layers I–III)
python -P tools/work_checks.py                   # host work gate (MP3NAV_MUSIC, MP3NAV_HA when set)
python -P tools/malformed_checks.py --ha         # 8,189 malformed files + HydrogenAudio pack
python -P compat/pvmp3/verify.py                 # pvmp3 drop-in shim host (L1–L3) + ARM1176 verifier
python -P tools/fetch_refs.py refs               # fetch pinned reference sources into refs/
python -P tools/arm/build_arm.py target/arm --thumb-harness   # ARM1176 builds + panic-free link proof
python -P tools/arm/gates.py target/arm --require-music       # ARM1176 gates (after run_bench.py)
python -P tools/arm/replay.py target/arm --require-corpus --ha # full ARM1176 corpus/malformed/HA replay
```

Crates: `mp3nav-core` (`no_std`, `#![forbid(unsafe_code)]` decoder), `mp3nav-ffi` (C ABI staticlib),
`mp3nav-check` (SPEC §7 test/fuzz oracles), `mp3nav-play` (standalone `mp3nav` CLI player & decoder).
Provenance: `PROVENANCE.md`.

## Fuzzing & Hardening

`crates/mp3nav-check` holds SPEC §7's oracles (`check_frame`, `check_stream`, `Settings`): per-call
rules and `Work` invariants on every call, stream identity across read patterns and window sizes,
seek independence, and re-open. `fuzz/` is a standalone workspace run in WSL with nightly
`cargo-fuzz`, libFuzzer, ASan, debug assertions, and overflow checks (`frame` and `stream` targets +
`mp3.dict`). Minimized reproducers live in `fuzz/regress/{frame,stream}/` and replay on every
`cargo test -p mp3nav-check`.

```
cargo test -p mp3nav-check
cargo run -p mp3nav-check --example check_files -- --both FILE...
wsl.exe bash -lc 'tools/fuzz/run.sh HEAD frame 600 4'
tools/fuzz/export.sh <frame|stream>
```

- **24 h campaign (`d4813c5`, 4 workers/target):** frame 35,075,326 execs (cov 1,951), stream
  4,418,167 execs (cov 2,655), 0 crashes / timeouts / OOMs, passing full ARM replay across both
  builds and APIs.
- **Pass-2 / unified head (`5f30576` / `254141f`, 2026-12-30):**
  - **2 h WSL2 libFuzzer + ASan campaign (6 workers/target):** `frame` 1 h = **2,667,968 execs**
    (cov 1,792, ft 12,689; 0 crashes / 0 timeouts / 0 OOMs), `stream` 1 h = **693,349 execs**
    (cov 2,511, ft 16,241; 0 crashes / 0 timeouts / 0 OOMs). Minimized corpus exported to
    `../mp3nav-rs-corpus`: **850** frame + **1,201** stream files (`2,051` total).
  - **Full ARM1176 Unicorn replay (`target/arm/replay_254141f.log` + `replay_254141f_rerun.log`):**
    **41,980 / 41,980 PASS** (`2,051` corpus + `8,189` malformed + `16` junk + `239` HydrogenAudio
    files × both `O3` and `-s` × both frame and stream APIs; `30,440` unaligned-checked runs,
    0 unaligned accesses, 0 T7 stack violations, 0 §7 limit breaches, 100% bit-identical PCM /
    `tell` / post-seek `skipped` vs host).
- **Malformed & HydrogenAudio gate (`tools/malformed_checks.py --ha`):** 8,189 generated malformed
  files + 239 HydrogenAudio files pass `check_files --both` and `work_dump` at both windows (`4,096`
  and `8,192` B) with three seeks (`MALFORMED GATE PASS`). HA precision vs FFmpeg (207 compared):
  median RMS **0.2891 LSB**, median max **1 LSB** (remaining > 1 LSB entries are correlation-lag
  artifacts on periodic tones, intentional damaged-frame acceptance differences, and unsupported
  mp3PRO SBR).
