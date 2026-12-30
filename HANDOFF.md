# MP3Nav Handoff (2026-12-30)

Clean-room Rust MPEG-audio (Layers I/II/III) decoder and standalone CLI player
for ARM1176 firmware — specifically the user's Garmin device project
(`C:\.Claude_Garmin`) — and portable C/Rust hosts, superseding the legacy
C/libMAD GPL prototype and PacketVideo OpenCORE `pvmp3`. Spec: `spec/SPEC.md`
(v0.8). Plans: `docs/superpowers/plans/` (Plans 1–4 done; Plan 5 safe-Rust
pass 2 passes all interim gates and sits within 1.2 M/s of Helix; Plan 6
firmware: `5f30576` runs on the Garmin unit in `v45X` / `v45Y`).

## Repos and branches

- **This repo:** `C:\.Claude_MP3_Rockbox\mp3nav-rs`, branch `main`.
  **All feature branches are merged into `main`** (`git branch --no-merged main`
  is empty):
  - `plan1-layer3-frame-decoder` through `plan5-speed-size` (merged 2026-12-15)
  - `safe-window-loop` (`a435140`, merged 2026-12-16)
  - `ha-pack-fixes` (`b85b4c3`, SPEC 0.8: 131,072 B first-frame search + VBRI
    tag frames; HydrogenAudio 240-file Octave score 94.17% → 94.79%; merged on
    `main` prior to `d85f3eb` / `5f30576`).
  - **2026-12-30 clean-room extensions (on `main`):**
    - Apple `iTunSMPB` gapless tags (`ID3v2.2 COM` / `v2.3 & v2.4 COMM`,
      ISO-8859-1 / UTF-8 / UTF-16LE/BE, bounded frame walk skipping large
      frames via `Window::skip`; LAME tag takes precedence).
    - De-emphasis (`50/15 µs` IEC 60908 & `CCITT J.17` ITU-T Rec. J.17 matched-z
      Q30 first-order IIR, zero cost on normal `emphasis == 0` / reserved `2`
      streams) with `DeemphasisMode::{Auto, Off, Force5015, ForceJ17}` in Rust,
      C ABI (`mp3nav_set_deemphasis` / `mp3nav_frame_set_deemphasis`), and CLI
      (`--deemphasis <auto|off|5015|j17>`).
    - Mid-stream initial bit-reservoir underflow muting on `Stream` (emits
      clean silence for initial starved Layer III frames, 0 frames lost;
      Frame API retains SPEC 6 `Bad`).
    - Frame API CRC status accessor (`Decoder::last_crc()` / C ABI
      `mp3nav_frame_last_crc`, backward-compatible without altering
      `mp3nav_frame_info`).
    - Optional Packet-Loss Concealment (`Stream::set_plc` / C ABI
      `mp3nav_set_plc` / CLI `--plc`, default OFF): 256-sample shift ramp-down,
      silence on consecutive drops, 128-sample ramp-in on recovery.
    - Opt-in caller-allocated VBR frame index (`SeekEntry`,
      `Stream::build_index` / `Stream::seek_indexed`, C ABI
      `mp3nav_build_index` / `mp3nav_seek_indexed`): zero heap allocation,
      power-of-2 adaptive stride compaction, exact duration upgrade, and
      sample-exact VBR seeking.
    - Only free-format (8 FAILs) and proprietary mp3PRO SBR (2 WARNs) remain
      intentionally excluded; **230 / 230** non-free-format/non-mp3PRO HA
      tests PASS (**96.25%** projected overall score, `06_gapless` 100%,
      `08_header_flags` 100%, `09_stream_damage` 100%, `13_extended` 84.62%).
  - **Remote:** `origin` → `https://github.com/MSIVST/MP3Nav.git` (private,
    pure clean-room Rust MIT/Apache-2.0 history; legacy GPLv2 C baseline
    backed up locally to `C:\.Claude_MP3_Rockbox\mp3nav-legacy-c-gpl-backup.bundle`).
- **C ABI headers:** canonical `crates/mp3nav-ffi/include/mp3nav.h`,
  `mp3nav_frame.h`, and `mp3nav_onstack.h`, with `mp3nav_rs*.h` kept as thin
  forwarding headers so existing Garmin scripts continue working unchanged.
- **Reusable drop-in `pvmp3` compatibility shim:** `compat/pvmp3/`
  (`pvmp3_compat.h`, `pvmp3_compat.c`, `test_pvmp3_compat.c`, `verify.py`,
  `README.md`). Clean-room C99/C11 adapter exposing `pvmp3_decoderMemRequirements`,
  `pvmp3_InitDecoder`, `pvmp3_framedecoder`, and `pvmp3_resetDecoder` over
  `mp3nav_frame.h`. Streaming-safe by default (`MP3NAV_PVMP3_DROP_TRUNCATED=0`),
  frame-exact silence on reservoir-starved headers (`MP3NAV_PVMP3_SILENCE_ON_BAD=1`),
  and optional private-stack trampoline (`MP3NAV_PVMP3_RUN_ON_STACK` /
  `MP3NAV_PVMP3_RUN_ON_STACK_EXTERN`).
- **Standalone CLI player & decoder (`crates/mp3nav-play` → `mp3nav`):**
  zero-dependency executable built on `mp3nav-core` with Windows WinMM live
  playback, 7 real-time visualizers, PowerShell/Unicode safety, `-R/--remote`
  control, plus cross-platform `-q`, `--info`/`--json`, stdin `-`, `-s` raw PCM,
  and `-w` WAV export.
- C predecessor (reference only — clean-room: do not copy decoder code from
  it): `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter` (MP3Nav C, GPL).
- Garmin project: `C:\.Claude_Garmin` (firmware RE + own firmware work;
  harness at `scripts/mp3nav_fw/`). Bench study:
  `analysis/mp3_decoder_bench_20261202/README.md` (Helix/minimp3/pvmp3/MP3Nav
  comparison that set the targets).
- Fuzz corpus (paired, outside repo): `C:\.Claude_MP3_Rockbox\mp3nav-rs-corpus`
  (850 frame + 1,201 stream freshly minimized files after 2026-12-30 2 h campaign).
  WSL fuzz clone: `~/mp3nav-rs-fuzz` (at `254141f`; corpus, artifacts, logs).

## Verified state (gates run 10 @ `5f30576` + 2026-12-30 soak & verification)

- **ARM GATES PASS** (run 10, `target/arm/gates_run10.log`): T3 13.11 (stream
  13.40), T4 15.41 (stream 15.79), T5 19.41 M instr/s (interim gates
  23.8/28.2/33.8; final targets 11.9/14.1/16.9 = Helix; run 9 was
  15.10/17.28/21.45, run 8 was 16.13/19.32/23.11). Size build (`-s`):
  13.19 / 15.65 / 21.58 M instr/s (stream 13.48 / 16.03; run 9 was
  23.56 / 26.13 — within 0.08 M/s / 0.6% of O3 on 128k). T7 stack peaks:
  frame 1,352 B (O3) / 1,336 B (`-s`), stream read/seek 1,352 / 1,304 B
  (onstack private 1,320 B, main 56 B) for O3 and 1,328 / 1,312 B (onstack
  private 1,328 B, main 56 B) for `-s` (run 9 was 1,840–1,908 B; interim
  2,048 / final 1,024). T8 reported (`-s`): frame 59,988 B (text 47,180,
  rodata 12,808), stream 75,731 B (text 62,912, rodata 12,819) vs final
  40,960. O3 size: frame 65,848 B (text 52,528, rodata 13,320; run 9 was
  67,920 B, run 8 was 72,148 B), stream 82,435 B (text 69,104, rodata
  13,331; run 9 was 89,543 B). T6 state 22,440 B ≤ 24,576; stream
  `mp3nav_memsize(8192)` = 36,352 B ≤ 38,312. T1/T2 precision: worst RMS
  0.2900 LSB (L3) / 0.2907 LSB (L12), max 0.74 / 0.82 LSB — at the Annex A
  floor (minimp3-class).
- Safe-Rust optimizations in `5f30576` (on top of `d85f3eb`;
  `#![forbid(unsafe_code)]`, panic-free ARM/Thumb links, 100% bit-identical
  PCM):
  - `toolchain/size`: host toolchain bumped to Rust 1.101.0 for stable
    `#[optimize(size)]` across cold paths (L1/L2, CRC, tags, Xing, seek,
    FFI setup, LSF/bounded fallbacks); ARM builds keep the pinned
    `1.98.0-nightly` (`2026-06-23`).
  - `synth`: unshifted Q22 DCT-32 fast path (`scan_mag32`, pre-split
    `g2`/`h2`, `#[inline(always)]` `dct2_8`/`dct2_4`/`dct2_2`, split
    `dct4_16_pre`/`dct4_16_post`, cold `dct32_q22_shifted`).
  - `hybrid`/`decoder`: straight-line `dct4_18_i32`, early-store
    `dct2_9_i32` (102 → 95 insns), 1× odd `long_out` (0 spill reloads),
    straight-line `fast_magnitude_18` + cold `all_zero_18`, straight-line
    `silent_subband`, outlined `hybrid_short_tail` and `read_lsf_bounded`,
    hoisted `pcm` slice and bounded post-granule `xr` tail zeroing in
    `decode_channels`.
  - `huffman`/`bits`: register bit cache `(bit, w, avail)` + branchless
    `peek32_fast` over `&[i32; 257]` (`end <= 8096`) + fixed `&[u16; 64]`
    root LUT, split into dedicated out-of-line `decode_pairs_nolb`,
    `decode_pairs_lb`, `decode_count1_a`, `decode_count1_b` helpers plus
    cold `decode_no_zero_slow`; branchless 2× `load_words`.
  - `requant`/`stereo`/`scalefactors`/`sideinfo`: out-of-line `put_band`
    with branchless 4× `count1`; `mid_side` 4× unrolled with `-2` sentinel
    emitting ARMv6 `smmul`/`smmla`/`qadd`; single-check MPEG-1 scalefactor
    group reader (`read_sf_group`, shrinking `read_mpeg1_into` in O3 from
    5.5 KB to 780 B); compact `SideBits` shifter in outlined
    `sideinfo::parse`.
- **2026-12-30 post-extension full verification sweep (all PASS):**
  - `cargo clippy --locked` (`-D warnings`) across `mp3nav-core` (default &
    `--features work`), `mp3nav-check`, `mp3nav-ffi --tests`, and `mp3nav-play`
    (0 warnings)
  - `cargo test --locked --workspace --release` (all tests PASS, including 7
    new `extensions.rs` tests + new C ABI tests + C11/C++11 `headers_compile`)
  - `tools/precision.py` (`PRECISION GATE PASS`: L3 worst RMS 0.2900 / max 1;
    L1/L2 worst RMS 0.2907 / max 1)
  - `tools/stream_checks.py` (`STREAM GATE PASS`: 67/67 files)
  - `tools/work_checks.py` with `MP3NAV_HA` (`WORK GATE PASS`: 110 fixtures +
    16 junk + 239 HA files, worst moved 0.125, 0 PCM diffs)
  - `tools/malformed_checks.py --ha` (`MALFORMED GATE PASS`: 8,189 malformed +
    239 HA files; 57,323 + 1,673 oracle checks, 0 failures)
  - Debug overflow-checked `check_files --both` over all 2,051 minimized fuzz
    corpus files (`0` failures)
  - `compat/pvmp3/verify.py` (`ALL PVMP3 COMPAT CHECKS PASS`: host direct
    22,488 B + onstack 26,584 B + 5/5 ARM1176 panic-free links)
  - `tools/arm/build_arm.py target/arm --thumb-harness`: **8/8 ARM & Thumb
    panic-free links** (0 data, 0 bss, 0 libgcc, 0 libc; `O3` frame text 54,024
    / rodata 13,536, `-s` frame text 48,304 / rodata 13,024; `O3` stream text
    75,832 / rodata 13,567, `-s` stream text 68,928 / rodata 13,055; T6
    `Decoder` 22,464 B ≤ 24,576; ARM Unicorn check: 0 unaligned accesses,
    frame stack 1,232 B, stream onstack private 1,328 B / main 56 B)
  - `tools/fw/build_blob.py` (fixed to use canonical `crates/mp3nav-ffi/include`
    directly) + `tools/fw/run_onstack_rs.py` on `fw_all.bin`: **24/24 streams
    `ONSTACK TEST OK`** (100% bit-identical to `mp3nav_pcm_rs.json`, peak stack
    direct 1,304 B, private 1,328 B, task 152 B — 0% speed or stack regression)
  - 240-file HydrogenAudio WAV audit vs 2026-12-18 baseline: all 5 `iTunSMPB`
    tracks exact length + seamless continuous set (`-24.5 dB`), `emphasis_5015`
    `+0.94 dB` PASS, `emphasis_ccitt_j17_flag_only` (`dl = -0.08 dB`,
    `dh = -17.32 dB`) PASS, `starts_mid_stream_reservoir_underflow` &
    `crc_stream_starting_mid_stream` both `0.0` frames lost / 0 diffs after
    head PASS; all other 215 decoded WAVs unchanged in length and ≤ 1 LSB.
  - `cargo test --locked --workspace` (0 failures)
  - `cargo clippy --locked` (`-D warnings`) across `mp3nav-core --lib`,
    `mp3nav-check --lib`, `mp3nav-ffi --release`, and `mp3nav-ffi --tests`
    (0 warnings)
  - `tools/precision.py` (L3 worst RMS 0.2900 / max 1; L1/L2 worst RMS 0.2907 / max 1)
  - `tools/stream_checks.py` (67 files, `STREAM GATE PASS`)
  - `tools/work_checks.py` with `MP3NAV_HA` (110 fixtures + 16 junk + 239 HA files,
    `WORK GATE PASS`)
  - `tools/malformed_checks.py --ha` (8,189 malformed + 239 HA files,
    `MALFORMED GATE PASS`; HA median RMS 0.2891 LSB, median max 1 LSB)
  - `tools/arm/replay.py --selftest` (`1000` prefixes PASS)
  - Debug/overflow-checked `check_files --both` over all 2,178 paired fuzz
    corpus files (`15,246` checks, 0 failures)
  - `tools/arm/build_arm.py target/arm --thumb-harness` (8/8 ARM & Thumb
    variants panic-free; text/rodata byte-identical to Run 10)
  - `tools/fw/run_onstack_rs.py` (`24/24` streams `ONSTACK TEST OK`, peak
    direct 1,304 B, private 1,328 B, task 152 B)
  - `compat/pvmp3/verify.py`: host direct + on-stack (`593` `run_on_stack`
    calls) bit-identical PCM across L3 MPEG-1, L3 MPEG-2, L2 MPEG-1, and
    L1 MPEG-1 (whole-buffer + 512 B chunked refill, reset/silence framing,
    `OUTPUT_BUFFER_TOO_SMALL`, alignment/null guards, 4 KiB junk forward
    progress), plus 5/5 ARM1176 panic-free links (`arm-direct` 1,234 B,
    `thumb-direct` 938 B, `arm-onstack` 1,262 B, `thumb-onstack` 966 B,
    `arm-minimal` 588 B; 0 data, 0 bss; `_Static_assert`-verified 32-bit
    `tPVMP3DecoderExternal` ABI layout).
- **2026-12-30 2 h WSL2 libFuzzer + ASan campaign on `254141f` (`5f30576`
  decoder, `~/mp3nav-rs-fuzz`, 6 workers/target):**
  - `frame` 1 h (`logs/frame-20261230T104319Z.log`): **2,667,968 execs**,
    cov 1,792, ft 12,689, corp 885 — **0 crashes, 0 timeouts, 0 OOMs, 0
    artifacts**. Exported minimized corpus: 850 files (`12,663` ft).
  - `stream` 1 h (`logs/stream-20261230T114350Z.log`): **693,349 execs**,
    cov 2,511, ft 16,241, corp 1,306 — **0 crashes, 0 timeouts, 0 OOMs, 0
    artifacts**. Exported minimized corpus: 1,201 files (`16,230` ft).
  - Earlier runs: 10 min × 8 workers on `5f30576` (574.8k execs, 0 crashes)
    and 24 h campaign on `d4813c5` (35.08M frame / 4.42M stream, 0 crashes).
- **2026-12-30 full ARM1176 Unicorn replay PASS on `254141f` / `5f30576`**
  (`target/arm/replay_254141f.log` + `target/arm/replay_254141f_rerun.log`):
  **41,980 / 41,980 runs PASS** across both `O3` and `-s` and both Frame &
  Stream APIs (`corpus` 2,051/2,051 × 4, `malformed` 8,189/8,189 × 4,
  `junk` 16/16 × 4, `ha` 239/239 × 4; 30,440 unaligned-checked runs, 0
  unaligned accesses, 0 T7 stack violations, 0 §7 limit breaches, 100%
  bit-identical PCM / `tell` / post-seek `skipped` vs host). Note: in the
  initial 10-worker run while WSL2 still held VM RAM, `corpus O3 stream` and
  1 file of `malformed -s stream` hit Win32 Error 1455 (commit limit); after
  `wsl --shutdown`, `target/arm/rerun_254141f.py` (6 workers) passed all
  2,051/2,051 `corpus O3 stream` + 1/1 missed malformed file cleanly.
  Panic-free ARM link is proven by `tools/arm/build_arm.py` on every build.
- Precision: worst RMS 0.2900 LSB vs FFmpeg float (16-bit rounding floor is
  0.289). The C MP3Nav had a 1–3 LSB synthesis error (Rockbox `costab12`
  typo + 14-bit ARMv5E window); ours does not — see bench README.

## Plan 6 (firmware) — running on the unit (`v45X` / `v45Y`)

- `tools/fw/build_blob.py` builds the Garmin harness blob (Thumb harness.c
  from `C:\.Claude_Garmin\scripts\mp3nav_fw\` + `libmp3nav_ffi.a`
  release-size, linked at 0x60000000): 75,500 B image.
- `tools/fw/run_onstack_rs.py` runs it under Unicorn against the Fuji v4.10
  firmware (`C:\.Claude_Garmin\extracted\Files_extracted_with_RGN_Tool\fw_all.bin`,
  exactly 24,359,424 B): **ONSTACK TEST OK** — direct == run-on-stack PCM
  across all 24 streams bit-identically to `tools/fw/mp3nav_pcm_rs.json`,
  seeks consistent, stack guards intact, 0 unaligned accesses, peak direct
  stack 1,304 B, private stack 1,328 B of 16 KiB, task stack 152 B of
  2,048 B (was 1,884 B private in run 9).
- `tools/fw/harness.bin` is a stream-API test harness and cannot go into the
  firmware: the unit's glue (`C:\.Claude_Garmin\scripts\mp3_v45b\mp3_glue.c`)
  calls the frame API from the slot 0x013ACA60..0x013BFF00 (79,008 B). The blob
  for that is built by `C:\.Claude_Garmin\scripts\mp3_rs\build_blob_rs.py` with
  the `release` profile; it fits because cold paths and Layer I/II code use
  `#[optimize(size)]`.
- **Unit blob from `5f30576`:**
  `target/fw/blob_5f30576/mp3_blob.bin` (67,400 B, `blob_end 0x013bd1a8`,
  11,608 B headroom below `0x013BFF00`, `BLOB OK (8 checks)`, down 6,192 B
  from v45U's 73,592 B and 1,984 B from `d85f3eb`'s 69,384 B).
- **On the unit:** packaged into `v410_v45x_mp3nav_rs_20261227` and then
  `v410_v45y_audio_polish_20261227` (with audio mixer ring alignment, 50%
  front ducking, smooth fade, and soft-ducking patches) under
  `C:\.Claude_Garmin\RELEASE_CANDIDATES\`. User report 2026-12-28 on `v45Y`:
  "Seems to work greeat on the garmin Unit." Previous builds (`v45S`, `v45T`,
  `v45U`, `v45X`) remain in `RELEASE_CANDIDATES\`; roll back with `v45T` if
  ever needed. Hardware cycles on the unit were never measured.
- **Not reported yet:** a 320 kbit/s MP3 while scrolling the map or
  recalculating a route, the heaviest hardware load.

## Plan 5 optimization ledger (detail in the plan doc's Rejected section)

Kept (cumulative profile 229.87M → 221.86M instr on `music_128k_stereo`, O3):
EXP43 table, TABLE_LEN 1024→256 (−3,840 B rodata, +0.03% instr), zero-slot
DCT guard, hybrid rotation entries via lane `ROTS` slices, in-place
`dct4_18` transpose + stage-3 output (−1.30% combined, with the
save-feeding fix `f406e33` — see below), chunked reservoir shift (memmove
gone, −828 B text), `SideInfo` in `Decoder` state (−56 B O3 stack),
index-based `decode_channels` (−1.40% via inlining), index-based synthesis
loop (neutral).

~22 measured-and-reverted experiments (do not retry without new evidence):
all Huffman peek variants, stereo pow2/clamp forms, requantize indexing,
outlines of hybrid/dct4_18/requantize, force-inline dct32 (+4.5%), in-place
DCT-II-32 graph (+0.07%), win-clamp hoisting, `put` indexing, window tap
factoring (an exact symmetry exists, plan 5 ledger; sharing the factors in safe
Rust costs more spills than it saves loads), alias zero-skip,
flushed-silence skip (0 slots in gate files), truncating DCT input map
(precision-safe but +0.47% net via reshuffle), accumulator BitReader (+5.9%),
opt-level "z" (breaks panic link).

**Hard lessons (costly ones):**
1. Run `tools/precision.py` after ANY hybrid/synth change — `cargo test`
   alone missed a stage-3 save/restore bug (outputs overwritten by restored
   inputs) that cost a full gates run. `f406e33` fixed it: saved components
   feed later DFT3 inputs directly, never restored into the array.
2. Judge optimizations by **total** profile instructions (better: estimated
   cycles, where `smull`/`smlal` cost 3, `smmla` 2, `smlawb` 1; workstream 9 is
   -0.8% by instructions and -9.6% by cycles), never by the edited function's
   share — inlining reshuffle routinely absorbs local
   gains (peek8, sign-bit, truncation map all looked good locally).
3. `target/arm/profile.py` (scratch, git-ignored) has a
   symbol-attribution artifact: blocks in gaps get attributed to preceding
   compiler-builtins symbols (`u64_div_rem`/`__divmoddi4` at both opt
   levels). Those rows are real work under the wrong name: `nm -S` gives
   `__aeabi_memclr*`/`__aeabi_memcpy*` no size, so the profiler skips them
   (found 2026-12-15). In the `-s` build zeroing arrays is about 8%.
4. At opt-level `s`, computed-index bounds checks survive that O3 elides
   (the panic-link proof catches them). `get`/`get_mut` forms are the safe
   idiom; direct indexing by computed expressions (`y[2*m]`, tuple-array
   `v[i]`) repeatedly failed the `-s` link.
5. Look at the hot loops' machine code, not only the profile: the 2026-12-15
   wins (stereo at 39 instructions a line, a 64-bit variable shift per
   requantised line) were plain there and invisible in the symbol shares.
   In `Synth::slot`, `iter().enumerate()` in place of an index cost 8%, a
   missing `take(8)` 4%, both together 13%: measure every tidy-up.
6. Changing any rounding makes `tools/fw/mp3nav_pcm_rs.json` stale: re-record
   it and compare with `stream_dump` (missed in `93b5d87`).
7. Frame-size effects of outlining are non-compositional: measure the
   chain, don't assume. Disjoint-lifetime outlines helped (stereo,
   decode_channels); in-chain outlines backfired (hybrid, dct4_18,
   requantize).

## Remaining work

1. **Worst-case test on the unit** (user): a 320 kbit/s MP3 while scrolling
   the map or recalculating a route on `v45Y` (`5f30576`, ~22% faster and
   6.2 KB smaller than `v45U`). Stutter would mean too little CPU; item 3 is
   the reserve for that.
2. **Plan 5 final gates (decision):** accept `13.11 / 15.41 / 19.41 M/s`
   (`-s`: `13.19 / 15.65 / 21.58`) in 100% safe Rust, or chase Helix
   (`11.9 / 14.1 / 16.9`) with ARM assembly. Polyphase synthesis (`Synth::slot`
   40.1% + `dct32` 17.1%) is 57.2% of instructions; remaining safe-Rust gains
   are ≤ ~0.25 M/s.
3. **Window loop in assembly** (reserve only): hand-scheduled ARMv5E
   `ldmia`/`smlawb`/`smlawt`/`qadd` in `Synth::slot` would recover ~1.0–1.5
   M/s, at the cost of `unsafe`. Left out by user choice; take up only if the
   unit stutters.
4. **Official `v1.0.0` release / tag (user decision):** `origin` is live on
   `https://github.com/MSIVST/MP3Nav` (private, 0 releases yet); tag and
   publish whenever ready (after optional hardware 320 kbps + map-scroll check).

## Environment and commands

- Windows 11, PowerShell. Workdir for most commands:
  `C:\.Claude_MP3_Rockbox\mp3nav-rs`.
- Host toolchain pinned 1.101.0 (`rust-toolchain.toml`); ARM builds invoke
  pinned `1.98.0-nightly` (`2026-06-23`). ARM GCC 14.2 rel1 at
  `C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin`.
- Env for gates: `MP3NAV_HA=C:\.Claude_MP3_Rockbox\ha_pack_20261218\mp3_test_files`;
  `MP3NAV_MUSIC` points to the 2 music excerpts when present; fixtures default
  to `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter\tests\fixtures` inside
  `tools/precision.py`.
- Gates: `python -P target/arm/run_gates.py` (scratch driver in `target/arm/`,
  git-ignored; regenerates `r_*.json` then runs `tools/arm/gates.py --require-music`;
  ~50 min).
- ARM build: `python -P tools/arm/build_arm.py target/arm --thumb-harness`
  (also the panic-link proof).
- Host tests & shim: `cargo test --locked --workspace` and
  `python -P compat/pvmp3/verify.py`.
- WSL fuzz clone at `~/mp3nav-rs-fuzz` (Ubuntu, nightly cargo-fuzz);
  logs in `~/mp3nav-rs-fuzz/logs/`, corpus in `~/mp3nav-rs-fuzz/corpus/`.
  Campaign script: `tools/fuzz/run.sh` in this repo.
