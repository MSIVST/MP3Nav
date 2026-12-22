# MP3Nav-RS

A clean-room MPEG audio decoder in Rust for bare-metal ARM1176 firmware, to replace MP3Nav (hardened
Rockbox libMAD, GPL). It keeps MP3Nav's C interface. Licence: MIT OR Apache-2.0.

**Status (2026-12-13):** plans 1 to 4 implemented: the Layer I, II and III frame decoder (MPEG-1,
2, 2.5), the C frame API (`crates/mp3nav-ffi/include/mp3nav_rs_frame.h`), the stream API
(`mp3nav_rs.h`, `mp3nav_rs_onstack.h`: open, read, gapless trim, seek), and host and ARM1176 test
tooling. Every gate passes on ARM1176 (see below). Plan 4 (hardening), task 1: the stream's zero-run
scan is bounded (a table of remembered runs), and the `work` feature counts each call's work against
the invariants of `docs/bounded-work.md` (host gate `tools/work_checks.py`). Task 2: the fuzz
harness (`crates/mp3nav-check` oracles, `fuzz/` targets, `tools/fuzz/` seeds and WSL runner; see
Fuzzing below). Task 3: the malformed set (8,189 generated damaged inputs, `tools/make_malformed.py`)
and its host gate (`tools/malformed_checks.py`, also over the HydrogenAudio pack with `--ha`).
Task 4: the carry-forwards from plans 1–3 (null empty frame input is TRUNCATED, an APEv2 footer
claiming under 32 bytes is not a tag, `Window` limit 0 ends at once, `stream_dump` reports each
call's C result, the frame after an incompatible one needs confirming) plus the missing pinning
tests; `stream_checks.py` takes its channel count from ffprobe and the ARM seek gate compares
post-seek skipped counts. Task 5: the ARM replay gate (`tools/arm/replay.py`, with
`tools/fuzz/settings.py` as the Python twin of `Settings::parse`, checked against
`check_files --print-settings`): the fuzz corpus (654 frame and 746 stream files), the malformed
set, the junk kinds and, with `--ha`, the HydrogenAudio pack, in both builds through both APIs
against the host (PCM, `tell`, post-seek skipped, T7, §7 limits, sampled unaligned checks). All
pass. Its first run found three harness artifacts, fixed in the gate: the adapter ctx `tell` is
32-bit (compared masked; a Xing F=0xFFFFFFFF tell exceeds 2^32), transient Unicorn allocation
failures under parallel load (one retry), and a read discarding a LAME trim decodes several
frames (the limit model takes per-call frames from `work_dump --frames`). `gates.py` now gates
the stream `alt`/`desc` slopes (12.5/11.8 and 11.7/10.8 instr/B ≤ 16). The 6 h pre-campaign
(both targets on the task-5 head) found no decoder defect: frame 9,581,555 execs at coverage
1951 clean; stream 2,282,497 execs at coverage 2635 with 30 crashes all from one oracle
composition flaw — after-seek segment reads in the identity runs end at capacity-dependent
positions that later seeks truncate — fixed in `mp3nav-check` with reproducers under
`fuzz/regress/stream/` (every artifact passes at the fixed head). Minimized corpora: 911 frame
and 1195 stream files. The 24 h campaign on that head (task 2's controller stage, 4 workers per
target) found nothing: frame 35,075,326 execs at coverage 1951 and stream 4,418,167 execs at
coverage 2655, zero crashes, timeouts or OOMs in either target (the stream target's only
artifacts are four slow units: 13–30 KB inputs taking 0.19–0.30 s each on the ASan build and
passing every oracle, the largest inputs through about ten decodes each). The minimized corpus
grew to 943 frame and 1235 stream files, and the final ARM replay over it, the malformed set,
the junk kinds and the HydrogenAudio pack passes in both builds (the two corpus-stream passes
after the seek-0 `run_bench` harness fix, 2178/2178 each). Plan 4 is complete; plan 5 (speed
and size) and plan 6 (firmware) remain.

| Document | Content |
|---|---|
| `spec/SPEC.md` | Targets (precision, speed, memory, formats, damaged input), clean-room rules, normative references, C interface, verification |
| `docs/superpowers/plans/2026-12-02-layer3-frame-decoder.md` | Plan 1: the Layer III frame decoder, its C API, and host and ARM1176 test tooling |
| `docs/superpowers/plans/2026-12-08-layers-1-2.md` | Plan 2: Layers I and II, their host and ARM1176 gates, and the C API test |
| `docs/superpowers/plans/2026-12-09-stream-api.md` | Plan 3: the stream API (tags, gapless, seek), its C API and run-on-stack variants, and its ARM1176 gates |

Targets, measured on ARM1176 in emulation:
- Helix's speed and memory.
- minimp3's precision.
- MP3Nav's format coverage and damaged-input behaviour.

The measurements behind them are in the benchmark of 2026-12-02 (see `spec/SPEC.md` §1). A feasibility
probe (`../mp3nav-rs-probe`, not clean-room) showed that Rust matches GCC on ARM1176 at the same
optimisation level, and that a panic-free link can be proven.

**Clean-room rule:** decoder code is written only from the ISO standards and the public-domain
sources named in `spec/SPEC.md` §2. Read §2 before contributing.

## Measured (plan 3, 2026-12-09; the Layer III rows were first measured in plan 1)

Instruction counts in emulation (Unicorn, CPU model ARM1176), not hardware cycles: multiplies, loads
with interlocks and taken branches cost more than one cycle on the real core. Build `mp3nav_rs_O3`
(profile `release`) unless noted; `mp3nav_rs_s` is profile `release-size` (opt-level "s").
Toolchain: rustc 1.98.0-nightly (f28ac764c, commit-date 2026-06-23, LLVM 22.1.7) with
`-Z build-std=core` for `armv6-none-eabi`, and Arm GNU Toolchain 14.2.Rel1 (arm-none-eabi-gcc
14.2.1 20241119) for the harness and the link. `build_arm.py` refuses another nightly unless given
`--any-nightly`, and records both versions in `manifest.json`. The numbers come from
`gates.py --require-music`, run with the two music excerpts.

| # | Target (plan 1 gate) | Measured | Files | Result |
|---|---|---|---|---|
| T1 | RMS error vs FFmpeg float ≤ 0.31 LSB | 0.2900 worst (`m1_cbr192_joint_sweep`) | the 22 files of the host gate: Layer III `valid/` (12), `container/` (8), 2 music excerpts | pass |
| T2 | Worst sample error ≤ 2 LSB | 0.74 (`music_320k_stereo`) | same 22 | pass |
| T3 | ≤ 23.8 M instr per audio second, 128 kbit/s music | 15.10 (`-s`: 23.56); Helix 11.9 | `music_128k_stereo.mp3` | pass |
| T4 | ≤ 28.2, 320 kbit/s music | 17.28 (`-s`: 26.13); Helix 14.1 | `music_320k_stereo.mp3` | pass |
| T5 | Worst single frame ≤ 33.8 M instr/s | 21.45 (`-s`: 33.73; `music_320k_stereo`, after replacing the `u128` `mant43` fallback past TABLE_LEN 256 with 3-step `u64` Newton-Raphson); the false sync inside ID3v2 album art that set it before (`id3v24_art_footer_vbr2_v1`, 32.38) is dropped as `Bad` by the §7 junk rule | same 22 | pass |
| T6 | Decoder state ≤ 24,576 B | 22,440 (`mp3nav_frame_memsize()`; grew by the in-state `SideInfo` field in plan 5) | every run (137 per build) | pass |
| T7 | Peak stack ≤ 2,048 B | O3 / `-s` peaks over all 137 frame runs: 1,840 / 1,820 (run 9, after outlining `huffman::decode_no_zero`, `alias`, and `window_sum_cold_taps`; run 8 was 1,720 / 1,844; plan 4 was 1,872 / 1,932). Layer I/II was 2,148 / 2,572 before `Side` moved into `Decoder` and the Layer III, parse and granule bodies became separate (`#[inline(never)]`) frames | every run (137 per build) | pass |
| T8 | Code + tables, size-optimised build (reported; final gate 40,960) | frame API build: 52,236 (text 39,144, rodata 13,092; run 8: 52,980; plan 2: 51,740; plan 1: 45,840). Build with the stream API linked (`mp3nav_rs_s_stream`): 67,999 (text 54,896, rodata 13,103; run 8: 68,743). O3 frame build: 67,920 (text 55,172, rodata 12,748; run 8: 72,148) | `mp3nav_rs_s` link map | reported |
| §7 | Bounded work: each call ≤ 2,000,000 + 16 × file length (stream API: + 1,024 per rejected header candidate) | worst 0.33 of its limit (`pristine_mad_layer_III_layer3_3043`, 688,355 instructions, 7,147 B); `-s` 0.43 (same file, 919,265). The free-format `ff_mdb_max_*` files (123,840 B skipped in one call) cost about 6 instr per byte; see the junk row | `malformed/`, `fuzz/`, `cve/` (29 files, the 4 Layer II files now decoded) | pass |
| L1/L2 | T1/T2 against FFmpeg on the Layer I/II set (SPEC has no Layer I/II speed target) | RMS 0.2907 (`gen/l1_m25_11k_mono_128`), max 0.82 (`l2_m1_44k_stereo_192_loud`); both builds; host gate: no failing CRC and a checked CRC on every protected file, no dropped frame, and a decoded length less than one frame (384 samples per channel for Layer I, 1,152 for Layer II) from FFmpeg's; all 42 files decode exactly the reference length | 42: the 4 Layer II `valid/` fixtures, 29 generated streams (`gen_l12`), 9 libtwolame encodes | pass |
| L1/L2 speed | Reported | worst file 38.68 M instr/s (`-s`: 48.16), worst frame 42.93 (`-s`: 52.65), both on `tl_44100_2ch_384k_dual` | same 42 | reported |
| §3 | No panic path, no unaligned access, Thumb callers | both builds link with the panic probe; 0 unaligned accesses; Thumb-harness PCM = ARM-harness PCM | `--check` and Thumb runs on 2 Layer III files; `--check` also on the 42 Layer I/II files (first 4,096 B of each) | pass |

Stream API (plan 3), through `mp3nav_open_memory` (`mem` = `mp3nav_memsize(8192)` bytes) and
`mp3nav_read(1152)` to the end, on the same ARM1176 harness (`run_bench.py --stream`; per call: instructions,
painted stack, skipped frames, PCM), O3 / `-s`. The PCM, open and end results, format, duration and
skipped count equal the host `stream_dump`'s in both builds.

| # | Target | Measured | Files | Result |
|---|---|---|---|---|
| Stream PCM | ARM = host (`stream_dump`), and the host's sample counts equal FFmpeg's (`tools/stream_checks.py`) | 98 / 98 files, both builds | 16 `valid/` (without `ff_*`), 8 `container/`, 1 `stream/`, 2 music excerpts, 42 Layer I/II, 29 damaged (`malformed/`, `fuzz/`, `cve/`) | pass |
| Seeks | The PCM of 4 reads after each seek equals the prefix of `stream_dump --seek T` | 11 / 11 files, both builds | `lame_cbr128_stereo`, `lame_t_cbr160` and `l2_m1_192_stereo_sweep` (CBR, seeks to 30,000, 12,000 and 66,000), and the 4 on-stack and 2 + 2 Thumb runs below | pass |
| Run on stack | The `_onstack` variants (private 4,096-word stack, memory callbacks) equal the plain runs | 4 / 4 files, both builds | `lame_cbr128_stereo`, `lame_vbr2_joint`, `m2_cbr64_22k_mono_sweep`, `l2_m1_192_stereo_sweep` (open, read to the end, seeks to 30,000 and 12,000) | pass |
| T7, stream | ≤ 2,048 B per call | plain, open / read / seek: 688 / 1,872 / 1,676 (`-s`: 648 / 1,924 / 1,996) over 107 runs (27 + 42 + 3 + 4 + 29 + 2; the damaged and junk runs also seek to 1,000, 30,000 and 4,000,000,000); `--onstack` private stack: 720 / 1,620 / 1,684 (`-s`: 680 / 1,940 / 2,012) | every run | pass |
| T7, main stack | ≤ 256 B under `--onstack` (measured below `stream_main`'s sp, so the library's frames only) | open / read / seek 56 / 40 / 40, both builds | the 6 `--onstack` runs | pass |
| §3 | 0 unaligned accesses in the stream calls; Thumb harness | 0 on `--check` runs with open, read to the end and seeks (first 4,096 B); Thumb-harness PCM (plain and `--onstack`) = ARM-harness PCM | 4 files; 2 files | pass |
| §6.1 Limits | Valid files: read ≤ 2,000,000; open ≤ 2,000,000 + 16 per byte; seek ≤ 2,000,000 x 22 + 16 per byte (SPEC allows a seek to decode or drop 21 frames) | worst read 1,151,805 (`tl_44100_2ch_384k_dual`; `-s` 1,405,381); worst open 191,369 (`l2_m1_384_stereo_clicks`; `-s` 193,978); worst seek 7,079,231 (`l2_m1_192_stereo_sweep`; `-s` 9,113,215; limit 44,581,792) | 76 runs | pass |
| §7 | Damaged files: each call ends; read ≤ 2,000,000 x (1 + frames skipped) + 16 per byte | worst read 724,182 (`l2_alloc_max_last_lsf`, limit 2,193,920; `-s` 854,457, `pristine_II_samples_layer12_303`); worst open 801,306 (`ff_mdb_max_mid_m1`, limit 3,981,440; `-s` 728,538) | `malformed/`, `fuzz/`, `cve/` (29 files) | pass |
| Junk slope | Per API and kind of junk, (instr at 2 MiB - instr at 512 KiB - 1,024 per added header candidate, stream only) / bytes ≤ 16, and every call ≤ 2,000,000 + 16 per byte (+ 1,024 per header candidate in the file, stream API; a seek 22 frames), plus the stream's seeks (1,000, 30,000, 4,000,000,000) against the host: 8 kinds at 512 KiB and 2 MiB between 20,000 B of music at each end (`tools/arm/make_junk.py`: `ff_mdb_max_last_m1` repeated, 0xFF, zeros, `FF E3 10` and `FF FF E0` repeated, a zero-run rescan layout, and `alt` and `desc`, the two layouts of ruling R24) | slope in instr per byte, O3 (`-s`): frame 1.7 to 13.0 (1.9 to 13.2) on the five gated kinds; stream 10.7 to 16.0 (9.8 to 15.0) on ffmdb, 0xFF and zeros; the dense kinds cost 433 to 488 (458 to 494) instr per rejected candidate, so their slope after the candidate term is negative. Reported, not gated: frame `FF E3 10` 17.7 (22.3), frame `alt` 11.0 and `desc` 4.1 (4.6), and the stream's `alt` 151.4 (150.5) and `desc` 54.8 (54.0): the worst call is 6.1 (6.1) and 2.3 (2.3) times its limit, SPEC §6.1's Known gap (plan 4) | 16 inputs, both APIs, both builds | pass, with `alt` and `desc` reported |
| Memory | `mp3nav_memsize(8192)` ≤ 38,312 | 35,472 | measured on the target | pass |
| Stream speed | Reported | 23.26 and 28.15 M instr per audio second on the 128 and 320 kbit/s music (`-s`: 32.84 and 39.44), against 22.97 and 27.77 for the frame API alone: open, reads and the trim add 0.3 to 0.4 M/s | the 2 music excerpts | reported |

Plan 4, task 1 (2026-12-10): the zero-run table and the work counters. Same harness and runs as above;
the rows that changed, O3 / `-s`:

| Gate | Target | Measured | Files | Result |
|---|---|---|---|---|
| Zero-run scan | Stream `alt` and `desc` junk: every call within §7's bound (reported, not gated) | slope 12.5 and 11.6 instr per byte (`-s` 11.7 and 10.8); worst call 0.84 and 0.83 of its limit (`-s` 0.82 and 0.81). Plan 3: 151.4 and 54.8 (150.5 and 54.0), worst call 6.1 and 2.3 times its limit. The stream `zero` kind stays at 16.0 (15.0), worst call 0.94 (0.89) | the 4 `alt` and `desc` inputs, both builds | reported |
| T7, stream | ≤ 2,048 B per call | open / read / seek 824 / 1,872 / 1,676 (`-s`: 800 / 1,924 / 2,004); `--onstack` private stack 856 / 1,620 / 1,684 (`-s`: 832 / 1,940 / 2,020) | every run | pass |
| Memory | `mp3nav_memsize(8192)` ≤ 38,312 | 36,256 (+784, the run table) | measured on the target | pass |
| T8, stream build | Reported | `mp3nav_rs_s_stream` 67,543 (text 50,872, rodata 16,671), +3,480; the frame API builds are unchanged | | reported |
| Work (host) | Every call: scan ≤ 3B + 64C and moved ≤ 8B + W(F + 2) (`docs/bounded-work.md`); the stream's PCM with the `work` feature equals `stream_dump`'s without it | worst scan 0.68 and worst moved 0.125 of the limit; PCM equal on every stream run | `tools/work_checks.py`: every fixture directory and the Layer I/II set (110), the 16 junk inputs, the 2 music excerpts, the HydrogenAudio pack (227 files); frame API, and the stream at 4,096 and 8,192 B with 3 seeks | pass |

The ARM PCM equals the host `decode_raw` PCM on all 22 Layer III files and all 42 Layer I/II files, in both builds. Layer I/II stack is below Layer III's (static frame sizes from disassembly, not measured: `mp3nav_frame_decode` 128 B and `frame_l12` 144 B at O3, 112 B and 152 B at `-s`). The Layer III gate files' stack rose from 1,428 to 1,572 B (O3; `-s` 1,804 to 1,884) when `frame_l3` became its own frame in plan 2, and is 1,612 B (`-s` 1,932) in plan 3; the `id3v24_art_footer_vbr2_v1` rise to 1,768 B in the first plan 2 build was the Layer I/II path: four false syncs inside the tag (1 Layer I, 3 Layer II) reached `frame_l12` and its 752 B frame, and it is 1,612 B now. Where the instructions
go (128 kbit/s music, `O3`, profiled after R32, before the final-review fixes added 0.04 M/s):
synthesis 41% (9.5 M/s), hybrid filter bank 27% (6.2), Huffman and bit reading 13% (3.0),
requantisation 10% (2.4), stereo 5% (1.1), memory copies 3% (0.7). The IMDCT keeps its i32 path on
all 22 gate files; some damaged data takes the i64 path (2 of the 3 CVE files and 1 of the 3 `huff_bigval_*` files).

Plan 5 (speed and size, in progress; `docs/superpowers/plans/2026-12-14-plan5-speed-size.md`):
the full ARM gates pass on the plan 5 head (2026-12-14, re-verified after the stack work)
with the numbers above — T3 22.97 → 22.36 M/s (EXP43 table, zero-slot DCT guard, hybrid
rotation entries, channel-loop indexing, in-state SideInfo, in-place IMDCT stages), T7 peaks
1,872/1,932 → 1,808/1,796 B (stereo and channel-decode outlines, in-place DFT stage), T8
stream build 69,135 → 66,647 B (TABLE_LEN 256 shrink, chunked reservoir copy, partly offset
by text growth). The final gates (T3 11.9, T7 1,024, T8 40,960)
remain open; the remaining profile mass is synthesis (41%), the IMDCT (19%) and Huffman
(13%), needing algorithmic work rather than reformulation (several measured regressions
are recorded in the plan doc).

Gates run 6 (2026-12-15) re-measured the table above after `huffman::symbol` inlining and the
high-word multiplies in the synthesis DCT: T3 22.36 -> 21.02, T4 27.04 -> 25.41, T5 31.03 -> 29.37.
Run 7 (2026-12-15), after plan 5 workstream 8: T3 16.25, T4 19.44, T5 23.23.
Run 8 (2026-12-15), after plan 5 workstream 9 (32-bit synthesis window sums): T3 16.13, T4 19.32, T5 23.11.
Run 9 (2026-12-22, `d85f3eb`), after the safe-Rust speed/size pass (`mant43_fast`, `peek32` + outlined Huffman, 2×9-point DCT-II `dct4_18`, `smlal` `alias`, `window_sum_cold_taps`): T3 15.10 (stream 15.40; `-s` 23.56), T4 17.28 (stream 17.67; `-s` 26.13), T5 21.45 (`-s` 33.73), T7 1,840 / 1,820 B, T8 52,236 / 67,999 B.

## Stream API (plan 3)

`mp3nav_rs.h` is MP3Nav's `mp3nav.h` (same names, types and values); `mp3nav_rs_onstack.h` is its
`mp3nav_onstack.h`. SPEC §6.1 is the contract.

```c
#include "mp3nav_rs.h"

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
  callbacks of any size or from memory. The output is the same for every window size, every way the
  callback splits the data and for callbacks and memory. A source with `seek` and `tell` is
  seekable; without them the stream is forward-only (`mp3nav_seek` returns `MP3NAV_ERR_UNSUP`).
  Any number of streams can be open at once, each in its own `mem`.
- **Open:** skips ID3v2 tags, excludes trailing ID3v1 and APEv2 tags, finds the first confirmed frame
  within 131,072 bytes, and reads the Xing/Info tag and the LAME extension, or a VBRI tag.
- **Gapless:** with a LAME extension the output starts at decoded sample D + 529 and, with the frame
  count F as well, ends before F x spf + 529 - P. `mp3nav_duration()` is exact (`mp3nav_duration_exact()`
  = 1) when F is present and the file is not several files joined; otherwise it is estimated from the
  bitrate, or -1 when the source is forward-only.
- **Seek:** `mp3nav_seek(s, 0)` returns to the state after open and repeats the output exactly. A
  CBR seek is sample-exact. Other seeks are estimates: with a Xing TOC the landing is within one frame
  of the target on the fixtures; with the mean-bitrate map it follows how far the local bitrate strays
  from the mean (3 frames on `valid/m1_vbr5_mono_clicks.mp3`); neither is guaranteed. The TOC is read
  as fractions of the audio bytes (B counts the tag frame) from the first audio frame (ledger R12). A
  seek's pre-roll walk decodes or drops at most 21 frames; the search before it can also drop
  incompatible frames, each consumed whole, so the per-byte bound covers it (SPEC §6.1). Frames
  starved by the seek's decoder reset are not counted in `mp3nav_skipped_frames`.
- **Damaged input:** a frame the decoder drops is skipped and counted (`mp3nav_skipped_frames`); zero
  bytes between frames are skipped silently; any other junk drops the bit reservoir; a read
  returns the samples of at most one frame (it may drop several first). After `MP3NAV_ERR_DECODE`, `read` and `seek` keep returning it.
- **Run on stack:** `mp3nav_open_onstack`, `mp3nav_read_onstack` and `mp3nav_seek_onstack` run the call
  with sp at the top of a stack that the caller gives (`MP3NAV_ONSTACK_WORDS` = 1,024 words) through a
  `run_on_stack(fn, arg, base, words)` function of the caller's. `tools/arm/start.S` has one in ARM
  state; declare yours `.type %function`, or a Thumb caller's `bl` runs it as Thumb.
- **Limits:** each call does at most 2,000,000 instructions per frame decoded, dropped or scanned, plus
  16 per byte skipped or read, plus 1,024 per rejected header candidate (SPEC §6.1 Limits, §7); a seek's
  bound is 22 frames of that. A rejected header candidate is a position where a valid header parses but
  the stream does not accept the frame there. Measured on 2 MiB of junk with a valid header every third
  byte, the stream spends about 500 instructions per rejected candidate (the frame API 53 to 67, since its
  calls return at each candidate). Only crafted input is that dense: random bytes hold about one valid
  header per 2,900 bytes. Plan 5 targets the stream's cost. **Zero-run scan (plan 4, SPEC §6.1
  Limits):** the stream confirms a frame followed by zeros by scanning the zero run. It remembers up to
  47 scanned runs of 64 bytes or more, so each zero byte is compared once, plus fewer than 64 bytes per
  candidate (`docs/bounded-work.md`). Plan 3 remembered one run, and the two layouts in `make_junk.py`
  (`alt`, look-aheads alternating between a long run and short ones; `desc`, look-aheads moving backwards
  through one run) took a call to 6.1 and 2.3 times the bound; the worst call is now 0.84 and 0.83 of it
  (O3; `-s` 0.82 and 0.81). The gates still report these two kinds rather than gate them.

## Known limitations of the frame API (plans 1 and 2)

- A false sync inside an ID3v2 tag (in album art, for example) can still decode as a frame of
  garbage when it needs no main data from before it (`main_data_begin` 0); the §7 junk rule
  starves the others (on `id3v24_art_footer_vbr2_v1` none decode now). The frame API has no
  look-ahead; the stream API skips tags and confirms each frame against the next header (ledger R29).
- Non-zero junk between frames (anything but zero bytes: a damaged header, unstripped ICY metadata)
  drops the bit reservoir, so the frames after it that reference earlier main data are `Bad`: a
  short dropout instead of misaligned audio (SPEC §7, ledger R31, R35).
- A protected frame whose CRC fails is still decoded. Rust callers see the failure in
  `FrameInfo.crc_ok`; the C `mp3nav_frame_info` has no field for it.
- Free-format streams (bitrate index 0) are rejected: their frames are skipped as junk; one call
  skips the whole free-format `malformed/` file (123,840 B, about 0.8 M instructions).
- A Layer III frame with damaged layer bits can decode as a Layer I or II frame of bounded garbage
  (and false syncs inside tags can do the same); the stream API checks consecutive headers (SPEC §7).
- Speed figures are emulator instruction counts, not ARM1176 cycles (see above).

## Known limitations of the stream API (plan 3)

- Only CBR seeks are sample-exact. A seek in a VBR file is an estimate: within one frame of the target
  with a Xing TOC on the fixtures, 3 frames with the mean bitrate on `m1_vbr5_mono_clicks`, and the end
  bound after it applies at the estimated position (SPEC §6.1, Accuracy).
- A forward-only source cannot seek, and has no duration unless a Xing tag gives the frame count.
- Free-format streams are not played (as for the frame API).
- Speed and stack figures are for the ARM1176 emulator (see above); the unit has not run this build.

## Commands

```
cargo test -p mp3nav-core                 # host tests (fixtures: MP3NAV_FIXTURES)
cargo test -p mp3nav-ffi                  # C API argument handling on the host
python -P tools/precision.py              # host precision gate (T1, T2) against FFmpeg, Layer III and Layer I/II sets
python -P tools/stream_checks.py          # host stream gate: stream_dump's sample counts against FFmpeg's, Layers I to III
cargo test --release -p mp3nav-core --features work   # work-counter tests (docs/bounded-work.md)
python -P tools/work_checks.py            # host work gate: every call's counters (MP3NAV_MUSIC, MP3NAV_HA when set)
python -P tools/fetch_refs.py refs        # fetch pinned reference sources into refs/
python -P tools/arm/build_arm.py target/arm --thumb-harness   # ARM1176 builds (pinned nightly, Arm GNU 14.2)
python -P tools/arm/gates.py target/arm --require-music   # ARM gates, after the run_bench.py runs in its docstring
python -P tools/arm/replay.py target/arm --require-corpus --ha   # ARM replay gate (plan 4 task 5; MP3NAV_CORPUS)
```

Crates: `mp3nav-core` (no_std decoder), `mp3nav-ffi` (C ABI staticlib for ARM; host tests only).
Provenance of every table and algorithm: `PROVENANCE.md`.

## Fuzzing (plan 4)

`crates/mp3nav-check` holds SPEC §7's oracles for both APIs (`check_frame`, `check_stream`,
`Settings`): per-call rules and work invariants on every call, stream identity across read
patterns and capacities, seek independence, and re-open. `fuzz/` is its own workspace (excluded
from the root one; built and run in WSL with nightly, cargo-fuzz, libFuzzer and ASan, with
debug assertions and overflow checks on) with `frame` and `stream` targets and `mp3.dict`.
Findings become minimized reproducers in `fuzz/regress/{frame,stream}/`, replayed on any host by
`cargo test -p mp3nav-check`. Seeds come from `tools/fuzz/seeds.py` (SPEC §8's sets, cut to
32,768 bytes; never the music excerpts or the HydrogenAudio pack).

```
cargo test -p mp3nav-check                  # oracles over fixtures (MP3NAV_FIXTURES) + reproducers
cargo run -p mp3nav-check --example check_files -- --both FILE...   # --settings HEX, --print-settings HEX too
MSYS_NO_PATHCONV=1 wsl.exe bash -c 'tools/fuzz/run.sh HEAD frame 600 4'   # from Git Bash; ignore the nested-virtualization warning
tools/fuzz/run.sh <commit> <frame|stream> <seconds> <workers>            # WSL-side clone ~/mp3nav-rs-fuzz
tools/fuzz/export.sh <frame|stream>                                      # minimized corpus to $MP3NAV_CORPUS
```

With `mp3nav-check` in the workspace, `cargo test --workspace` builds `mp3nav-core` with the
`work` feature (feature unification); the ARM build selects `mp3nav-ffi` alone and never does
(`cargo tree -p mp3nav-ffi -e features` has no `work`).

Smoke runs on `cdf52e9` (2026-12-10, 600 s × 4 workers per target, WSL): frame 234,609 execs,
coverage 1,819, corpus 963 files, 0 findings; stream 38,625 execs (each input runs several
decodes through the oracles), coverage 2,446, corpus 979 files, 0 findings. Minimized exports:
654 frame and 746 stream files. The 6 h pre-campaign found one stream-oracle flaw (fixed, with
reproducers); the 24 h campaign on the fixed head found nothing (frame 35,075,326 execs,
coverage 1951; stream 4,418,167 execs, coverage 2655; zero crashes/timeouts/OOMs, four benign
slow units), and the ARM replay passes on the final corpus (943 frame and 1235 stream files).

The malformed set (`tools/make_malformed.py --count`, 8,189 files from 63 bases: cuts, ID3v2 and
APEv2 tag damage, Xing/LAME field damage, first-frame header field mutations) passes
`tools/malformed_checks.py` (`MALFORMED GATE PASS`: `check_files --both` and `work_dump` at both
windows with the three seeks, no findings). Over the HydrogenAudio pack (`--ha`, 227 files) the
checks pass too; precision against FFmpeg (reported, not gated): 197 files compared, median RMS
0.2887 LSB, median max 1 LSB. Of the 19 files over 1 LSB RMS, 16 are comparison lag artifacts
(periodic channel-mode/bonus tones whose silent middle segment misaligns `compare()`'s channel-0
correlation; at the other channel's lag both channels match to 0.3 LSB), 2 are stream-damage
files whose frame acceptance differs by design, and `10_signal_stress-low_freq_20hz_31hz.mp3`
(RMS 150, max 254) is a lag artifact too: `compare()` picks lag -2255 on the 20 Hz tone, and at
the true lag, -2257, it is RMS 0.289, max 0.58 (2026-12-15). 30 files are not comparable
(free-format, empty/tag-only, and too-short gapless tracks). These are for the controller to
judge; none was fixed in task 3.
