# MP3Nav-RS Handoff (2026-12-15)

Clean-room Rust MPEG-audio (Layers I/II/III) decoder replacing MP3Nav (the
user's hardened Rockbox libMAD, C) for ARM1176 firmware — specifically the
user's Garmin device project (`C:\.Claude_Garmin`). Spec: `spec/SPEC.md`
(v0.7). Plans: `docs/superpowers/plans/` (Plans 1–4 done, Plan 5 speed/size
in progress, Plan 6 firmware blob — see below).

## Repos and branches

- **This repo:** `C:\.Claude_MP3_Rockbox\mp3nav-rs`, branch
  `plan5-speed-size` stacked on `plan4-hardening` → `plan3-stream-api` →
  `plan2-layers-1-2` → `plan1-layer3-frame-decoder` → `main` (spec only).
  ~105 commits ahead of main. **No remote.** HEAD at handoff: `5327f6d`.
- C predecessor (reference only — clean-room: do not copy decoder code from
  it): `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter` (MP3Nav C, GPL).
- Garmin project: `C:\.Claude_Garmin` (firmware RE + own firmware work;
  harness at `scripts/mp3nav_fw/`). Bench study:
  `analysis/mp3_decoder_bench_20261202/README.md` (Helix/minimp3/pvmp3/MP3Nav
  comparison that set the targets).
- Fuzz corpus (paired, outside repo): `C:\.Claude_MP3_Rockbox\mp3nav-rs-corpus`
  (943 frame + 1,235 stream minimized files). WSL fuzz clone:
  `~/mp3nav-rs-fuzz` (corpus, artifacts, logs; target/ was mostly cleaned).

## Verified state (gates run 7, 2026-12-15: plan 5 workstream 8 in)

- **ARM GATES PASS** (run 7, `target/arm/gates_run7.log`): T3 16.25, T4 19.44,
  T5 23.23 M instr/s (interim gates 23.8/28.2/33.8; final targets
  11.9/14.1/16.9 = Helix). T7 stack peaks 1,720 B (O3) / 1,780 B (`-s`) vs
  interim 2,048 / final 1,024. T8 reported: frame 51,932 B, stream 67,463 B
  vs final 40,960. T6 state 22,440 B ≤ 24,576. T1/T2 precision: worst RMS
  0.2899 LSB, max 1 — at the Annex A floor (minimp3-class).
- Host gates: `cargo test --locked --workspace`, `tools/precision.py`,
  `tools/stream_checks.py`, `tools/work_checks.py` all PASS.
- 24 h fuzz campaign clean (frame 35.08M execs, stream 4.42M, 0 crashes);
  ARM replay PASS on final corpus. Panic-free ARM link is proven by
  `tools/arm/build_arm.py` on every build (undefined
  `mp3nav_rs_panic_is_reachable` = fail).
- Precision: worst RMS 0.2899 LSB vs FFmpeg float (16-bit rounding floor is
  0.289). The C MP3Nav had a 1–3 LSB synthesis error (Rockbox `costab12`
  typo + 14-bit ARMv5E window); ours does not — see bench README.

## Plan 6 (firmware blob) — done in emulation, needs hardware

- `tools/fw/build_blob.py` builds the Garmin harness blob (Thumb harness.c
  from `C:\.Claude_Garmin\scripts\mp3nav_fw\` + `libmp3nav_ffi.a`
  release-size, linked at 0x60000000): 66,324 B image.
- `tools/fw/run_onstack_rs.py` runs it under Unicorn against the Fuji v4.10
  firmware (`C:\.Claude_Garmin\extracted\Files_extracted_with_RGN_Tool\fw_all.bin`,
  exactly 24,359,424 B): **ONSTACK TEST OK** — direct == run-on-stack PCM,
  seeks consistent, stack guards intact, 0 unaligned accesses (subset),
  peak private stack 1,884 B of 16 KiB. Recorded baselines:
  `tools/fw/mp3nav_pcm_rs.json` (ours differ from C baselines in last-bit
  rounding only). Rockbox analysis in the Plan 6 doc is superseded background.
- **Remaining:** load `tools/fw/harness.bin` into the Garmin firmware build
  and run the on-unit listening/loading test. Needs the physical device.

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
factoring (exact analysis: zero cross-output coincidences), alias zero-skip,
flushed-silence skip (0 slots in gate files), truncating DCT input map
(precision-safe but +0.47% net via reshuffle), accumulator BitReader (+5.9%),
opt-level "z" (breaks panic link).

**Hard lessons (costly ones):**
1. Run `tools/precision.py` after ANY hybrid/synth change — `cargo test`
   alone missed a stage-3 save/restore bug (outputs overwritten by restored
   inputs) that cost a full gates run. `f406e33` fixed it: saved components
   feed later DFT3 inputs directly, never restored into the array.
2. Judge optimizations by **total** profile instructions, never by the
   edited function's share — inlining reshuffle routinely absorbs local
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

1. **Plan 6 on-unit test** (needs hardware). `tools/fw/harness.bin` is a
   stream-API test harness and cannot go into the firmware: the unit's glue
   (`C:\.Claude_Garmin\scripts\mp3_v45b\mp3_glue.c`) calls the frame API
   from the slot 0x013ACA60..0x013BFF00 (79,008 B). The blob for that is
   built by `C:\.Claude_Garmin\scripts\mp3_rs\build_blob_rs.py` with the
   `release` profile; it fits because the Layer I/II code is compiled for
   size (`optimize(size)`, nightly, ARM only).
2. **Plan 5 final gates** (research-grade, in expected-value order):
   fast-polyphase window identity (512 mults/slot is the exact FIR cost;
   exact factoring exhausted), lower-multiply DCT-II/DCT-IV factorizations
   (current Chen-Hao/DFT8 forms costed near-optimal; LLM-style merging is
   the known gap, ~1% class), structural `frame_l3` (856 B) /
   `long_subband<i64>` (648 B) frame cuts for T7, T8 bundle (~2.5 KB:
   LUT 13-bit packing −1,006 B/~+3% Huffman, memcpy elimination ~536 B —
   individually poor rates, decide once against the T3 margin).
3. **Window loop in assembly** (plan 5 workstream 8): measured -14% at 128k,
   -11% at 320k on top of run 7, but it needs `unsafe`. Left out on
   2026-12-15 by the user's choice; take it up if the unit stutters.
4. The HA `low_freq_20hz_31hz` outlier is closed: a lag artifact of
   `compare()`, RMS 0.289 at the true lag (2026-12-15).

## Environment and commands

- Windows 11, PowerShell. Workdir for most commands:
  `C:\.Claude_MP3_Rockbox\mp3nav-rs`.
- Toolchain pinned 1.100.1 (rust-toolchain file); ARM GCC 14.2 rel1 at
  `C:\Program Files (x86)\Arm GNU Toolchain arm-none-eabi\14.2 rel1\bin`.
- Env for gates: `MP3NAV_MUSIC=C:\Users\kncar\AppData\Local\Temp\claude\5f147874afb657c0\0f5cf055-60ab-42b9-9d1e-551d2f6df066\scratchpad\mp3bench_files`
  (music excerpts), fixtures default to the starter repo path inside
  `tools/precision.py`. HA pack path for work_checks/precision HA sections
  is not in this session's scratchpad (optional sections skip cleanly).
- Gates: `python -P target/arm/run_gates.py` (scratch driver in
  `target/arm/`, git-ignored; regenerates all `r_*.json` then runs
  `tools/arm/gates.py --require-music`; ~50 min, run in background).
  Quick profile: `python -P target/arm/profile.py mp3nav_rs_O3 <mp3>`
  (scratch profiler — block-hook PC histogram by symbol; its first arg is
  the variant, then files).
- ARM build: `python -P tools/arm/build_arm.py target/arm --thumb-harness`
  (also the panic-link proof). Host tests: `cargo test --locked --workspace`.
- Commit convention: narrow commits with measurements in the body, ending
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` +
  `Claude-Session: https://claude.ai/code/session_015k5jny64seVgkR4uB3JLtN`
  (update the session trailer for a new session; verify full URL — a
  truncated trailer had to be amended once).
- WSL fuzz clone at `~/mp3nav-rs-fuzz` (Ubuntu, nightly cargo-fuzz);
  logs in `~/mp3nav-rs-fuzz/logs/`, corpus in `~/mp3nav-rs-fuzz/corpus/`.
  Campaign script: `tools/fuzz/run.sh` in this repo.
