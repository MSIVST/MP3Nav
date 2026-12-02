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
| MPEG-1 scalefactor band starts, long (23) and short (14), 44.1/48/32 kHz | PDMP3 @ `2a206a3` `g_sf_band_indices`; cross-checked against minimp3 @ `48e3a08` `g_scf_long`/`g_scf_short` rows 5-7 (the generator exits non-zero on disagreement); ISO/IEC 11172-3 Annex B | `tools/gen_tables.py` -> `crates/mp3nav-core/src/tables/sfb.rs` |
| MPEG-2 (22.05/24/16 kHz) and MPEG-2.5 (11.025/12/8 kHz) scalefactor band starts | minimp3 @ `48e3a08` `g_scf_long`/`g_scf_short` rows 0-4 (band widths, summed to starts); ISO/IEC 13818-3 Annex B; MPEG-2.5 extension (11.025 and 12 kHz share minimp3 row 0) | `tools/gen_tables.py` -> `crates/mp3nav-core/src/tables/sfb.rs` |
| LSF `nr_of_sfb_block` partition counts (6 rows x long/short/mixed) | minimp3 @ `48e3a08` `g_scf_partitions` entries 4-27 (its rows: long, mixed, short); ISO/IEC 13818-3 2.4.3.2 | `tools/gen_tables.py` -> `crates/mp3nav-core/src/tables/sfb.rs` |
| Band-table selection by version and sample rate | ISO/IEC 11172-3, 13818-3, MPEG-2.5 extension | `crates/mp3nav-core/src/tables/sfb.rs` (template in `tools/gen_tables.py`) |
| MPEG-1 scalefactors: slen1/slen2 by `scalefac_compress`, scfsi groups 0-5/6-10/11-15/16-20, long/short/mixed order | ISO/IEC 11172-3 2.4.1.7, 2.4.2.7; SPEC 4.2 | `crates/mp3nav-core/src/l3/scalefactors.rs` |
| `pretab` (long sfb 0-20; band 21 = 0) | ISO/IEC 11172-3 Annex B; SPEC 4.2 | `crates/mp3nav-core/src/l3/scalefactors.rs` |
| LSF scalefactors: `scalefac_compress` -> slen1-4, preflag and partition row, incl. the intensity right-channel variant (`scalefac_compress / 2`); illegal intensity position 2^slen - 1 | ISO/IEC 13818-3 2.4.3.2; SPEC 4.2 (slen ranges checked against minimp3's `g_mod` behaviour) | `crates/mp3nav-core/src/l3/scalefactors.rs` |
| Illegal intensity position of the bands without scalefactors (long 21, short 12) repeats the band below | Implementer choice, consistent with minimp3's reuse of the band below's is_pos for the top band | `crates/mp3nav-core/src/l3/scalefactors.rs` |
| Huffman codes of big_values tables 1-31 (16-23 share table 16's code, 24-31 table 24's), linbits, count1 tables A and B | PDMP3 @ `2a206a3` `g_huffman_table` decode trees (split at their `g_huffman_table_N[len]` markers, walked into code lists) and `g_huffman_main` (linbits, sharing; its table-33 offset `+2261` points inside table 24 and is not used: table 33 is the tree after table 32); every code cross-checked against minimp3 @ `48e3a08` `tabs`/`tabindex`/`tab32`/`tab33`/`g_linbits`; trees checked complete, alphabets against ISO/IEC 11172-3 Annex B sizes, table 1 against the task brief, count1 A against Annex B Table B.7, count1 B = 4-bit 15 - vwxy (the generator exits non-zero on any mismatch) | `tools/gen_tables.py` -> `crates/mp3nav-core/src/tables/huffman.rs` |
| Huffman decode lookup `LUT` (first level indexed by 6 bits, further levels by at most 4; u16 leaf/link entries) | Original design (multi-level table lookup), generated from the code lists above | `tools/gen_tables.py` -> `crates/mp3nav-core/src/tables/huffman.rs`; walk in `crates/mp3nav-core/src/l3/huffman.rs` |
| Spectral Huffman decoding: big_values pairs in 3 regions (starts from the long band table; pure short blocks: region1 at 3 x short band 3, no region2), linbits after a 15, sign bits, count1 quads (v, w, x, y) with sign bits | ISO/IEC 11172-3 2.4.1.7, 2.4.2.7; SPEC 4.2; short-block region rule cross-checked against PDMP3 @ `2a206a3` | `crates/mp3nav-core/src/l3/huffman.rs` |
| Damaged input in Huffman decoding: region starts clamped to 576 and 2 x big_values (a band past the table means 576); a pair or quad needing bits past part2_3_length is dropped and decoding stops; count1 values past line 575 dropped (their sign bits are still read); tables 4 and 14 decode as table 0 | SPEC 7; tables 4 and 14 treated as empty, as PDMP3 and minimp3 both do | `crates/mp3nav-core/src/l3/huffman.rs` |
