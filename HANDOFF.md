# MP3Nav-RS Handoff (2026-12-26)

Clean-room Rust MPEG-audio (Layers I/II/III) decoder replacing MP3Nav (the
user's hardened Rockbox libMAD, C) for ARM1176 firmware — specifically the
user's Garmin device project (`C:\.Claude_Garmin`). Spec: `spec/SPEC.md`
(v0.7). Plans: `docs/superpowers/plans/` (Plans 1–4 done; Plan 5 speed/size
passes the interim gates, final targets not met; Plan 6 firmware: plays on the
unit, worst-case load not reported — see below).

## Repos and branches

- **Branch `ha-pack-fixes`** (2026-12-18, from `main` at `8d2fbeb`): SPEC 0.8, a
  first-frame search limit of 131,072 bytes (was 65,536) and VBRI tag frames.
  Stream API only; the frame-API code (the unit's) is unchanged. HydrogenAudio
  pack, 240 files scored with the site's Octave scripts
  (`C:\.Claude_MP3_Rockbox\ha_score_20261218`): 94.17% → 94.79%, and no other
  test changed. The user decided on 2026-12-18 to leave out iTunSMPB, free
  format, emphasis, the CRC mid-stream start and mp3PRO; that is the rest of
  the 5.2 points lost.
- **Branch `safe-window-loop`** (2026-12-15, from `main` at `337bc11`): the
  synthesis window in 32-bit sums with one-cycle multiplies, safe Rust (plan 5
  workstream 9). All gates pass; merged into `main` on 2026-12-16 at
  `a435140`, and on the unit in firmware v45U.
- **This repo:** `C:\.Claude_MP3_Rockbox\mp3nav-rs`, branch `main`. Plans 1–5
  were merged into it on 2026-12-15 (fast-forward, `c8c9c5e` → `dcf45fb`, 153
  commits). The `plan1-…` to `plan5-speed-size` branches still exist and hold
  nothing that `main` lacks. **No remote**, and no
  other backup is recorded.
- C predecessor (reference only — clean-room: do not copy decoder code from
  it): `C:\.Claude_MP3_Rockbox\libmad-arm1176-starter` (MP3Nav C, GPL).
- Garmin project: `C:\.Claude_Garmin` (firmware RE + own firmware work;
  harness at `scripts/mp3nav_fw/`). Bench study:
  `analysis/mp3_decoder_bench_20261202/README.md` (Helix/minimp3/pvmp3/MP3Nav
  comparison that set the targets).
- Fuzz corpus (paired, outside repo): `C:\.Claude_MP3_Rockbox\mp3nav-rs-corpus`
  (943 frame + 1,235 stream minimized files). WSL fuzz clone:
  `~/mp3nav-rs-fuzz` (corpus, artifacts, logs; target/ was mostly cleaned).

## Verified state (gates run 10, 2026-12-26: safe-Rust speed/size pass 2 at `5f30576`)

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
  13,331; run 9 was 89,543 B). T6 state 22,440 B ≤ 24,576. T1/T2 precision:
  worst RMS 0.2900 LSB (L3) / 0.2907 LSB (L12), max 0.74 / 0.82 LSB — at
  the Annex A floor (minimp3-class).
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
- Host gates: `cargo test --locked --workspace` (all passed), `cargo clippy
  --locked -p mp3nav-core --lib -- -D warnings`, `-p mp3nav-check --lib --
  -D warnings`, `tools/precision.py`, `tools/stream_checks.py` (67 files),
  `tools/work_checks.py`, `tools/malformed_checks.py` (8,189 files), and
  paired fuzz corpus + junk set through debug/overflow-checked
  `check_files --both` (2,194 files, 15,358 checks, 0 failures) all PASS.
- Fuzzing on `5f30576` (2026-12-26, WSL `~/mp3nav-rs-fuzz`, 8 workers):
  `frame` 10 min (469,167 execs, cov 1,792, ft 12,611, corp 893, 0 crashes,
  0 OOMs; 1 transient timeout under parallel CPU load replayed in 22 ms),
  `stream` 10 min (105,638 execs, cov 2,507, ft 16,124, corp 1,288,
  0 crashes, 0 timeouts, 0 OOMs). The earlier 24 h fuzz campaign (frame
  35.08M execs, stream 4.42M, 0 crashes) ran on `d4813c5`.
- ARM replay PASS on final corpus (`d4813c5`; not yet re-run on `5f30576`,
  takes > 4 h). Panic-free ARM link is proven by `tools/arm/build_arm.py`
  on every build (undefined `mp3nav_rs_panic_is_reachable` = fail).
- Precision: worst RMS 0.2900 LSB vs FFmpeg float (16-bit rounding floor is
  0.289). The C MP3Nav had a 1–3 LSB synthesis error (Rockbox `costab12`
  typo + 14-bit ARMv5E window); ours does not — see bench README.

## Plan 6 (firmware) — on the unit since 2026-12-15

- `tools/fw/build_blob.py` builds the Garmin harness blob (Thumb harness.c
  from `C:\.Claude_Garmin\scripts\mp3nav_fw\` + `libmp3nav_ffi.a`
  release-size, linked at 0x60000000): 75,500 B image.
- `tools/fw/run_onstack_rs.py` runs it under Unicorn against the Fuji v4.10
  firmware (`C:\.Claude_Garmin\extracted\Files_extracted_with_RGN_Tool\fw_all.bin`,
  exactly 24,359,424 B): **ONSTACK TEST OK** — direct == run-on-stack PCM
  across all 24 streams bit-identically to `tools/fw/mp3nav_pcm_rs.json`,
  seeks consistent, stack guards intact, 0 unaligned accesses, peak direct
  stack 1,304 B, private stack 1,328 B of 16 KiB, task stack 152 B of
  2,048 B (was 1,884 B private in run 9). Rockbox analysis in the Plan 6
  doc is superseded background.
- `tools/fw/harness.bin` is a stream-API test harness and cannot go into the
  firmware: the unit's glue (`C:\.Claude_Garmin\scripts\mp3_v45b\mp3_glue.c`)
  calls the frame API from the slot 0x013ACA60..0x013BFF00 (79,008 B). The blob
  for that is built by `C:\.Claude_Garmin\scripts\mp3_rs\build_blob_rs.py` with
  the `release` profile; it fits because cold paths and Layer I/II code use
  `#[optimize(size)]`.
- **Fresh unit blob built from `5f30576` (2026-12-26):**
  `target/fw/blob_5f30576/mp3_blob.bin` (67,400 B, `blob_end 0x013bd1a8`,
  11,608 B headroom below `0x013BFF00`, `BLOB OK (8 checks)`, down 6,192 B
  from v45U's 73,592 B and 1,984 B from `d85f3eb`'s 69,384 B); not yet
  flashed onto the unit.
- **On the unit:** firmware v45U, with the decoder at `a435140` (blob 73,592 B),
  confirmed by the hash of the file on the card. User report 2026-12-16:
  "mp3nav-rs seems to work great!". v45U keeps the v45T fix in the firmware's
  seek handler (about 100 ms of the track start played on resume; not a decoder
  fault). v45S had the decoder at `01233e8` ("fast and sounds great",
  2026-12-15). All are in `C:\.Claude_Garmin\RELEASE_CANDIDATES\`; roll back
  with v45T. Cycles on the unit were never measured.
- **Not rerun on this decoder:** the 4+ hour ARM replay and the long fuzz runs
  (the 24 h runs covered `d4813c5`).
- **Not reported yet:** a 320 kbit/s MP3 while scrolling the map or
  recalculating a route, the heaviest load.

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

1. **Worst-case test on the unit** (the user): a 320 kbit/s MP3 while
   scrolling the map or recalculating a route (optionally packaging
   `target/fw/blob_5f30576/mp3_blob.bin`, which is ~22% faster and 6.2 KB
   smaller than v45U's `a435140`). Stutter would mean too little CPU;
   item 3 is the reserve for that.
2. **Plan 5 final gates.** Open user decision: chase Helix (`11.9 / 14.1 /
   16.9`), or accept `13.11 / 15.41 / 19.41 M/s` (`-s`: `13.19 / 15.65 /
   21.58`) in 100% safe Rust. Polyphase synthesis (`Synth::slot` 40.1% +
   `dct32` 17.1%) now accounts for 57.2% of total instructions; remaining
   safe-Rust gains across the rest of the crate are ≤ ~0.15–0.25 M/s, so
   closing the final ~1.2 M/s gap to Helix requires ARM assembly (item 3).
3. **Window loop in assembly** (plan 5 workstream 8): `Synth::slot` alone
   is 4.98 M/s (5.25 M/s with `window_sum_cold_taps`), where LLVM's ARMv6
   bottom-up scheduler cannot interleave two window outputs without spills;
   hand-scheduled ARMv5E `ldmia`/`smlawb`/`smlawt`/`qadd` would recover
   ~1.0–1.5 M/s, but requires `unsafe`. Left out by the user's choice; take
   it up only if the unit stutters.
4. **Long fuzz / ARM replay**: 10 min × 8-worker fuzz runs on `5f30576`
   were clean (574.8k execs combined, 0 crashes); a full 24 h fuzz campaign
   and the 4+ hour ARM replay remain optional before release.
5. **Backup or remote**: the user chooses where.
6. The HA `low_freq_20hz_31hz` outlier is closed: a lag artifact of
   `compare()`, RMS 0.289 at the true lag (2026-12-15).

## Environment and commands

- Windows 11, PowerShell. Workdir for most commands:
  `C:\.Claude_MP3_Rockbox\mp3nav-rs`.
- Host toolchain pinned 1.101.0 (`rust-toolchain.toml`); ARM builds invoke
  pinned `1.98.0-nightly` (`2026-06-23`). ARM GCC 14.2 rel1 at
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
