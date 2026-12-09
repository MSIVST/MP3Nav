# MP3Nav-RS

A clean-room MPEG audio decoder in Rust for bare-metal ARM1176 firmware, to replace MP3Nav (hardened
Rockbox libMAD, GPL). It keeps MP3Nav's C interface. Licence: MIT OR Apache-2.0.

**Status (2026-12-09):** plans 1 and 2 implemented: the Layer I, II and III frame decoder (MPEG-1,
2, 2.5), the C frame API (`crates/mp3nav-ffi/include/mp3nav_rs_frame.h`), and host and ARM1176 test
tooling. Every gate passes on ARM1176 (see below).

| Document | Content |
|---|---|
| `spec/SPEC.md` | Targets (precision, speed, memory, formats, damaged input), clean-room rules, normative references, C interface, verification |
| `docs/superpowers/plans/2026-12-02-layer3-frame-decoder.md` | Plan 1: the Layer III frame decoder, its C API, and host and ARM1176 test tooling |
| `docs/superpowers/plans/2026-12-08-layers-1-2.md` | Plan 2: Layers I and II, their host and ARM1176 gates, and the C API test |

Targets, measured on ARM1176 in emulation:
- Helix's speed and memory.
- minimp3's precision.
- MP3Nav's format coverage and damaged-input behaviour.

The measurements behind them are in the benchmark of 2026-12-02 (see `spec/SPEC.md` §1). A feasibility
probe (`../mp3nav-rs-probe`, not clean-room) showed that Rust matches GCC on ARM1176 at the same
optimisation level, and that a panic-free link can be proven.

**Clean-room rule:** decoder code is written only from the ISO standards and the public-domain
sources named in `spec/SPEC.md` §2. Read §2 before contributing.

## Measured (plan 2, 2026-12-09; the Layer III rows were first measured in plan 1)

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
| T3 | ≤ 23.8 M instr per audio second, 128 kbit/s music | 23.01 (`-s`: 32.54); Helix 11.9 | `music_128k_stereo.mp3` | pass |
| T4 | ≤ 28.2, 320 kbit/s music | 27.82 (`-s`: 39.06); Helix 14.1 | `music_320k_stereo.mp3` | pass |
| T5 | Worst single frame ≤ 33.8 M instr/s | 31.56 (`-s`: 45.66; `music_320k_stereo`); the false sync inside ID3v2 album art that set it before (`id3v24_art_footer_vbr2_v1`, 32.38) is now dropped as `Bad` by the §7 junk rule, and that file peaks at 24.61 | same 22 | pass |
| T6 | Decoder state ≤ 24,576 B | 22,344 (`mp3nav_frame_memsize()`; `Decoder` is 22,340, of which the Layer I/II `Side` is 320) | every run (137 per build) | pass |
| T7 | Peak stack ≤ 2,048 B | O3 / `-s`, per run set, including the adapter's frames: 1,572 / 1,884 on each of the 22 Layer III gate files and the 2 check files; 716 / 1,116 on each of the 42 Layer I/II files; damaged files 1,832 / 1,884 (O3: set by data on which the IMDCT takes its i64 path, `huff_bigval_last_inplace_m1` and CVE files 00211 and 00212). Layer I/II was 2,148 / 2,572 before `Side` moved into `Decoder` and the Layer III, parse and granule bodies became separate (`#[inline(never)]`) frames | every run (137 per build) | pass |
| T8 | Code + tables, size-optimised build (reported; final gate 40,960) | 51,740 (text 35,080, rodata 16,660); plan 1: 45,840 (+5,900 for Layers I and II, of which 236 B come from the R14 stack split into separate `#[inline(never)]` frames); `O3`: 83,020 | `mp3nav_rs_s` link map | reported |
| §7 | Bounded work: each call ≤ 2,000,000 + 16 × file length | worst 0.33 of its limit (`pristine_mad_layer_III_layer3_3043`, 691,644 instructions, 7,147 B); `-s` 0.44 (same file, 922,536) | `malformed/`, `fuzz/`, `cve/` (29 files, the 4 Layer II files now decoded) | pass |
| L1/L2 | T1/T2 against FFmpeg on the Layer I/II set (SPEC has no Layer I/II speed target) | RMS 0.2903 (`gen/l1_m25_11k_mono_128`), max 0.82 (`l2_m1_44k_stereo_192_loud`); both builds; host gate: no failing CRC and a checked CRC on every protected file, no dropped frame, and a decoded length less than one frame (384 samples per channel for Layer I, 1,152 for Layer II) from FFmpeg's; all 42 files decode exactly the reference length | 42: the 4 Layer II `valid/` fixtures, 29 generated streams (`gen_l12`), 9 libtwolame encodes | pass |
| L1/L2 speed | Reported | worst file 38.68 M instr/s (`-s`: 48.15), worst frame 42.93 (`-s`: 52.65), both on `tl_44100_2ch_384k_dual` | same 42 | reported |
| §3 | No panic path, no unaligned access, Thumb callers | both builds link with the panic probe; 0 unaligned accesses; Thumb-harness PCM = ARM-harness PCM | `--check` and Thumb runs on 2 Layer III files; `--check` also on the 42 Layer I/II files (first 4,096 B of each) | pass |

The ARM PCM equals the host `decode_raw` PCM on all 22 Layer III files and all 42 Layer I/II files, in both builds. Layer I/II stack is below Layer III's (static frame sizes from disassembly, not measured: `mp3nav_frame_decode` 128 B and `frame_l12` 144 B at O3, 112 B and 152 B at `-s`). The Layer III gate files' stack rose from 1,428 to 1,572 B (O3; `-s` 1,804 to 1,884) when `frame_l3` became its own frame; the `id3v24_art_footer_vbr2_v1` rise to 1,768 B in the first plan 2 build was the Layer I/II path: four false syncs inside the tag (1 Layer I, 3 Layer II) reached `frame_l12` and its 752 B frame, and it is 1,572 B now. Where the instructions
go (128 kbit/s music, `O3`, profiled after R32, before the final-review fixes added 0.04 M/s):
synthesis 41% (9.5 M/s), hybrid filter bank 27% (6.2), Huffman and bit reading 13% (3.0),
requantisation 10% (2.4), stereo 5% (1.1), memory copies 3% (0.7). The IMDCT keeps its i32 path on
all 22 gate files; some damaged data takes the i64 path (2 of the 3 CVE files and 1 of the 3 `huff_bigval_*` files).

## Known limitations of the frame API (plans 1 and 2)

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
- A Layer III frame with damaged layer bits can decode as a Layer I or II frame of bounded garbage
  (and false syncs inside tags can do the same) until plan 3's header check.
- Speed figures are emulator instruction counts, not ARM1176 cycles (see above).

## Commands

```
cargo test -p mp3nav-core                 # host tests (fixtures: MP3NAV_FIXTURES)
cargo test -p mp3nav-ffi                  # C API argument handling on the host
python -P tools/precision.py              # host precision gate (T1, T2) against FFmpeg, Layer III and Layer I/II sets
python -P tools/fetch_refs.py refs        # fetch pinned reference sources into refs/
python -P tools/arm/build_arm.py target/arm --thumb-harness   # ARM1176 builds (pinned nightly, Arm GNU 14.2)
python -P tools/arm/gates.py target/arm --require-music   # ARM gates, after the run_bench.py runs in its docstring
```

Crates: `mp3nav-core` (no_std decoder), `mp3nav-ffi` (C ABI staticlib for ARM; host tests only).
Provenance of every table and algorithm: `PROVENANCE.md`.
