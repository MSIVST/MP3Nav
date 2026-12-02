# Provenance

Clean-room rules: `spec/SPEC.md` section 2. One line per table and algorithm.

| Item | Source | Where |
|---|---|---|
| Bitrate tables (MPEG-1 L1/L2/L3, MPEG-2/2.5 L1, L2/L3) | ISO/IEC 11172-3, 13818-3; values as listed in SPEC 4.1 | `crates/mp3nav-core/src/header.rs` |
| Sample-rate tables (MPEG-1, 2, 2.5) | ISO/IEC 11172-3, 13818-3, MPEG-2.5 extension; SPEC 4.1 | `crates/mp3nav-core/src/header.rs` |
| Frame length formulas, samples per frame | ISO/IEC 11172-3 2.4.2.3, 13818-3; SPEC 4.1 | `crates/mp3nav-core/src/header.rs` |
| Layer III side-info length (32/17/17/9 bytes) | ISO/IEC 11172-3 2.4.1.7, 13818-3 | `crates/mp3nav-core/src/header.rs` |
| CRC-16 (poly 0x8005, init 0xFFFF, MSB first) | ISO/IEC 11172-3 2.4.3.1 (Annex B.1) | `crates/mp3nav-core/src/crc.rs` |
| MSB-first bit reader | Original; no external source | `crates/mp3nav-core/src/bits.rs` |
| Reference downloads (PDMP3 `pdmp3.c`, minimp3 `minimp3.h`) | Pinned commits, `tools/fetch_refs.py` | `refs/` (untracked) |
| Layer III side-info syntax, field widths, LSF variant (no scfsi/preflag, 9-bit scalefac_compress) | ISO/IEC 11172-3 2.4.1.7, 2.4.2.7; 13818-3; SPEC 4.2 | `crates/mp3nav-core/src/l3/sideinfo.rs` |
| Implied region0_count (8 short non-mixed, else 7) and region1_count (20 - region0_count) for window_switching_flag = 1 | ISO/IEC 11172-3 2.4.2.7, 13818-3 (values cross-checked against public-domain `refs/pdmp3.c`) | `crates/mp3nav-core/src/l3/sideinfo.rs` |
| Bit reservoir (main_data_begin semantics, 511-byte history window) | ISO/IEC 11172-3 2.4.1.7, 2.4.3.4; SPEC 4.2 | `crates/mp3nav-core/src/l3/reservoir.rs` |
