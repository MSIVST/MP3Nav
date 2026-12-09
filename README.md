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

## Measured (plan 1, 2026-12-08, after the final-review fixes)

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
| T3 | ≤ 23.8 M instr per audio second, 128 kbit/s music | 22.99 (`-s`: 32.60); Helix 11.9 | `music_128k_stereo.mp3` | pass |
| T4 | ≤ 28.2, 320 kbit/s music | 27.79 (`-s`: 39.19); Helix 14.1 | `music_320k_stereo.mp3` | pass |
| T5 | Worst single frame ≤ 33.8 M instr/s | 31.55 (`music_320k_stereo`); the false sync inside ID3v2 album art that set it before (`id3v24_art_footer_vbr2_v1`, 32.38) is now dropped as `Bad` by the §7 junk rule, and that file peaks at 24.61 | same 22 | pass |
| T6 | Decoder state ≤ 24,576 B | 22,024 (`mp3nav_frame_memsize()`; `Decoder` is 22,020) | every run | pass |
| T7 | Peak stack ≤ 2,048 B | 1,688 (`-s`: 1,804), including the adapter's frames, set by damaged data on which the IMDCT takes its i64 path (`huff_bigval_last_inplace_m1`, CVE files 00211 and 00212); 1,428 on each of the 22 gate files (`-s`: 1,804 on each gate file) | every run (53 per build) | pass |
| T8 | Code + tables, size-optimised build (reported; final gate 40,960) | 45,840 (text 29,800, rodata 16,040); `O3`: 71,240 | `mp3nav_rs_s` link map | reported |
| §7 | Bounded work: each call ≤ 2,000,000 + 16 × file length | worst 0.31 of its limit (`ff_mdb_max_last_m1`, 1,214,498 instructions skipping 123 KB of junk); `-s` 0.39 (`huff_bigval_last_inplace_m1`) | `malformed/`, `fuzz/`, `cve/` (29 files; the 4 Layer II files are dropped until plan 2) | pass |
| §3 | No panic path, no unaligned access, Thumb callers | both builds link with the panic probe; 0 unaligned accesses; Thumb-harness PCM = ARM-harness PCM | `--check` and Thumb runs on 2 files | pass |

The ARM PCM equals the host `decode_raw` PCM on all 22 files, in both builds. Where the instructions
go (128 kbit/s music, `O3`, profiled after R32, before the final-review fixes added 0.04 M/s):
synthesis 41% (9.5 M/s), hybrid filter bank 27% (6.2), Huffman and bit reading 13% (3.0),
requantisation 10% (2.4), stereo 5% (1.1), memory copies 3% (0.7). The IMDCT keeps its i32 path on
all 22 gate files; some damaged data takes the i64 path (2 of the 3 CVE files and 1 of the 3 `huff_bigval_*` files).

## Known limitations of the frame API (plan 1)

- A false sync inside an ID3v2 tag (in album art, for example) can still decode as a frame of
  garbage when it needs no main data from before it (`main_data_begin` 0); the §7 junk rule
  starves the others (on `id3v24_art_footer_vbr2_v1` none decode now). The frame API has no
  look-ahead; plan 3's stream API skips tags (ledger R29).
- Non-zero junk between frames (anything but zero bytes: a damaged header, unstripped ICY metadata)
  drops the bit reservoir, so the frames after it that reference earlier main data are `Bad`: a
  short dropout instead of misaligned audio (SPEC §7, ledger R31, R35).
- A protected frame whose CRC fails is still decoded. Rust callers see the failure in
  `FrameInfo.crc_ok`; the C `mp3nav_frame_info` has no field for it.
- Free-format streams (bitrate index 0) are rejected: their frames are skipped as junk.
- Layer I and II frames return `Bad` until plan 2.
- Speed figures are emulator instruction counts, not ARM1176 cycles (see above).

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
