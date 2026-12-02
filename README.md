# MP3Nav-RS

A clean-room MPEG audio decoder in Rust for bare-metal ARM1176 firmware, to replace MP3Nav (hardened
Rockbox libMAD, GPL). It keeps MP3Nav's C interface. Licence: MIT OR Apache-2.0.

**Status (2026-12-02):** specification and the first implementation plan. No decoder code yet.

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

## Commands

```
cargo test -p mp3nav-core                 # host tests (fixtures: MP3NAV_FIXTURES)
python -P tools/fetch_refs.py refs        # fetch pinned reference sources into refs/
```

Crates: `mp3nav-core` (no_std decoder), `mp3nav-ffi` (C ABI staticlib, ARM only, not built on host).
Provenance of every table and algorithm: `PROVENANCE.md`.
