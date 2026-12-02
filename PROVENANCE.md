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
