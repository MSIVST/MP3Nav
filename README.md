# MP3Nav-RS

A clean-room MPEG audio decoder in Rust for bare-metal ARM1176 firmware, to replace MP3Nav (hardened
Rockbox libMAD, GPL). It keeps MP3Nav's C interface. Licence: MIT OR Apache-2.0.

**Status (2026-12-08):** plan 1 implemented: the Layer III frame decoder (MPEG-1, 2, 2.5), the C
frame API (`crates/mp3nav-ffi/include/mp3nav_rs_frame.h`), and host and ARM1176 test tooling.
Every plan 1 gate passes on ARM1176 (see below).

| Document | Content |
|---|---|
| `spec/SPEC.md` | Targets (precision, speed, memory, formats, damaged input), clean-room rules, normative references, C interface, verification |
| `docs/superpowers/plans/2026-12-02-layer3-frame-decoder.md` | Plan 1: the Layer III frame decoder, its C API, and host and ARM1176 test tooling |

Targets, measured on ARM1176 in emulation:
- Helix's speed and memory.
- minimp3's precision.
- MP3Nav's format coverage and damaged-input behaviour.

The measurements behind them are in the benchmark of 2026-12-02 (see `spec/SPEC.md` §1). A feasibility
probe (`../mp3nav-rs-probe`, not clean-room) showed that Rust matches GCC on ARM1176 at the same
optimisation level, and that a panic-free link can be proven.

**Clean-room rule:** decoder code is written only from the ISO standards and the public-domain
sources named in `spec/SPEC.md` §2. Read §2 before contributing.

## Measured (plan 1, 2026-12-08, after the optimisation round R32)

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
| T1 | RMS error vs FFmpeg float ≤ 0.31 LSB | 0.2896 worst (`m1_cbr192_joint_sweep`) | the 22 files of the host gate: Layer III `valid/` (12), `container/` (8), 2 music excerpts | pass |
| T2 | Worst sample error ≤ 2 LSB | 0.68 (`m25_cbr32_11k_joint_sweep`) | same 22 | pass |
| T3 | ≤ 23.8 M instr per audio second, 128 kbit/s music | 22.95 (`-s`: 32.58); Helix 11.9 | `music_128k_stereo.mp3` | pass |
| T4 | ≤ 28.2, 320 kbit/s music | 27.75 (`-s`: 39.14); Helix 14.1 | `music_320k_stereo.mp3` | pass |
| T5 | Worst single frame ≤ 33.8 M instr/s | 32.38, a false sync inside ID3v2 album art (`id3v24_art_footer_vbr2_v1`), timed by the harness at the stream's channel count and rate; 31.54 on `music_320k_stereo` | same 22 | pass |
| T6 | Decoder state ≤ 24,576 B | 22,024 (`mp3nav_frame_memsize()`; `Decoder` is 22,020) | every run | pass |
| T7 | Peak stack ≤ 2,048 B | 1,688 (`-s`: 1,796), including the adapter's frames; 1,428 unless the IMDCT takes its i64 path | every run (53 per build) | pass |
| T8 | Code + tables, size-optimised build (reported; final gate 40,960) | 45,556 (text 29,516, rodata 16,040); `O3`: 71,068 | `mp3nav_rs_s` link map | reported |
| §7 | Bounded work: each call ≤ 2,000,000 + 16 × file length | worst 0.31 of its limit (`ff_mdb_max_last_m1`, 1,214,783 instructions skipping 123 KB of junk); `-s` 0.39 | `malformed/`, `fuzz/`, `cve/` (29 files; the 4 Layer II files are dropped until plan 2) | pass |
| §3 | No panic path, no unaligned access, Thumb callers | both builds link with the panic probe; 0 unaligned accesses; Thumb-harness PCM = ARM-harness PCM | `--check` and Thumb runs on 2 files | pass |

The ARM PCM equals the host `decode_raw` PCM on all 22 files, in both builds. Where the instructions
go (128 kbit/s music, `O3`): synthesis 41% (9.5 M/s), hybrid filter bank 27% (6.2), Huffman and bit
reading 13% (3.0), requantisation 10% (2.4), stereo 5% (1.1), memory copies 3% (0.7). The IMDCT's
i64 path is never taken on the music excerpts and the 12 `valid/` fixtures; damaged data (CVE files,
overflowing `big_values`, the false sync in album art) takes it.

## Commands

```
cargo test -p mp3nav-core                 # host tests (fixtures: MP3NAV_FIXTURES)
cargo test -p mp3nav-ffi                  # C API argument handling on the host
python -P tools/precision.py              # host precision gate (T1, T2) against FFmpeg
python -P tools/fetch_refs.py refs        # fetch pinned reference sources into refs/
python -P tools/arm/build_arm.py target/arm --thumb-harness   # ARM1176 builds (pinned nightly, Arm GNU 14.2)
python -P tools/arm/gates.py target/arm --require-music   # ARM gates, after the run_bench.py runs in its docstring
```

Crates: `mp3nav-core` (no_std decoder), `mp3nav-ffi` (C ABI staticlib for ARM; host tests only).
Provenance of every table and algorithm: `PROVENANCE.md`.
