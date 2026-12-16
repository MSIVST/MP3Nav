# MP3Nav-RS Plan 5: Speed and Size Implementation Plan

**Goal:** Meet SPEC §1's final gates: T3 ≤ 11.9, T4 ≤ 14.1, T5 ≤ 16.9 M instr/s,
T7 ≤ 1,024 B stack, T8 ≤ 40,960 B code+tables (size build, stream API linked),
without breaking T1/T2 precision, §5 per-stage bounds, §7 bounded work, or the
panic-free ARM link.

**Status at plan start** (branch `plan5-speed-size`, stacked on plan 4, after
`006bdf3` + `824e7c2`): T3 ≈ 22.7 M/s, T7 1,932 B, T8 67,827 B (stream) /
52,200 B (frame). All measured on ARM1176 emulation (Unicorn), never hardware.

**Status 2026-12-14 evening** (HEAD `f406e33`+`67d081d`, gates run 5 PASS):
T3 22.36, T4 27.04, T5 31.03 M/s; T7 1,808/1,796 B; T8 51,116 B (frame) /
66,647 B (stream). Kept wins since plan start: EXP43 table, TABLE_LEN 256
(−3,840 B rodata), zero-slot DCT guard, hybrid rotation entries, in-place
`dct4_18` stages (−0.74% stage 3), chunked reservoir shift (memmove gone),
`SideInfo` in state, index-based `decode_channels` (−1.40%). Everything
else tried measured neutral-or-worse (see Rejected experiments); the
remaining gaps need algorithmic redesigns (workstreams 1–2) or the T8
bundle decision (workstream 6).

**Status 2026-12-15** (gates run 6 PASS): T3 21.02, T4 25.41, T5 29.37 M/s; T7 1,816/1,788 B; T8
50,856 B (frame) / 66,387 B (stream). Added: `huffman::symbol` inlining, high-word multiplies in the
synthesis DCT (workstream 7).

**Status 2026-12-15, later** (gates run 7 PASS): T3 16.25, T4 19.44, T5 23.23 M/s; T7 1,720/1,780 B;
T8 51,932 B (frame) / 67,463 B (stream). Added: workstream 8.

## Measured baseline (2026-12-14, O3, `music_128k_stereo.mp3`)

Block-hook PC histogram by symbol (`target/arm/profile.py`, scratch tooling;
total 227,545,741 instructions ≈ 22.7 M/s over ~10 s of audio):

| Symbol | Share | Notes |
|---|---|---|
| `Synth::slot` (window sums) | 26.5% | 512 i64 mults/slot; ~2,180 instr/slot/channel |
| `hybrid::long_subband` (both lanes) | 19.0% | DCT-IV18: 21 rots + 6 DFT3 + 36 window mults per subband |
| `synth::dct32` | 15.1% | 109 mults in 26 rots; function is 5,292 B static, stack-array graph |
| `decoder::frame_l3` | 13.1% | Mostly inlined `stereo::process` (MS i64 mul/clamp per line) + hybrid glue |
| Huffman (`symbol`+`decode`+`value`) | 12.8% | Multi-level LUT, `peek` per level |
| `requantize` (+ closure) | 9.6% | After the EXP43 table (`006bdf3`, −0.94%) |

Function sizes (O3 `bench.elf`): `frame_l3` 13,444 B, `dct32` 5,292 B,
`long_subband<i64>` 8,176 B, `long_subband<i32>` 3,508 B, `Synth::slot` 2,596 B.

## Workstreams (in expected-value order)

1. **Synthesis DCT/window (41.6% combined).** The `dct2_32` graph passes
   `[L; N]` arrays by value through `split`/`interleave`/`dct4`; disassembly
   shows per-element stack spills. An in-place formulation on one `[i32; 32]`
   buffer (decimation-in-place, same rotations) should recover most spill
   overhead. Any reordering of rounding steps must re-pass SPEC §5's synthesis
   bound (RMS ≤ 0.02, max ≤ 0.1 LSB vs f64 Annex A, `synth.rs` tests) and the
   `dct_graph_is_dct2_within_headroom` L1 argument. The window's 512 mults are
   the exact FIR cost; reducing them needs a fast-polyphase identity, not
   reformatting — investigate only with a proven identity and §5 re-checks.
   **Outcome:** in-place graph implemented and measured +0.07% O3 (rejected,
   see below); window factoring measured (only `out_0` pairs, −0.06% for
   +560 B — rejected; the "zero cross-output coincidences" found here was
   wrong, see the correction in the ledger).
2. **IMDCT-36 rotations (in `long_subband`'s 19%).** 21 rots + 6×DFT3 per
   subband. `Lane::rot` for `i32` does `r.min(len-1)` clamps and bounds-checked
   table loads (hybrid.rs:92-99); passing `[cos, sin]` values like synth does
   removes the clamp. Split-radix DCT-IV variants are a later, riskier step.
   **Done:** rotation entries via lane `ROTS` slices (`9077ae9`, −0.17%);
   in-place transposed DFT stage (`309a964`) and in-place stage-3 output
   with scalar saves (`a873b08`+fix `f406e33`, −1.30% combined). Remaining:
   split-radix DCT-IV (research-grade).
3. **Stereo MS (inside `frame_l3`'s 13.1%).** Per line: 2 i64 mults + rounding
   + i64 clamp. Precision budget (§5 stereo ≤ 16 Q26 units) forbids narrower
   constants at extreme magnitudes; keep Q31 exactness. Look at loop-level
   structure (limit lines already applied) rather than per-line formulas.
   **Outcome:** per-band pow2-factor specialization measured zero-effect
   (intensity coding rare in the excerpts); MS formulations all identical
   codegen. Stereo is now a separate frame (`stereo::process`, 176 B).
4. **Huffman bit supply (12.8%).** `BitReader::peek` reloads 5 bytes per call.
   A refillable accumulator reader would touch every caller (scalefactors,
   CRC, L12) — do it as one change with the §7 work counters re-checked, not
   per-callsite patches (see rejected experiments).
   **Outcome:** all reader variants measured (accumulator +5.9%, hoisted
   window +1.05M, peek8 −0.02% net, sign-bit +0.06%, batched signs +0.97%
   at 128k): the stateless peek is optimal. One win did come from inlining
   instead: `huffman::symbol` force-inlined (`5563ab5`, −1.32% 128k, −2.85%
   320k). Canonical decode would still be slower than the LUT walk.
5. **T7 stack (≤1024 B).** Current peak 1,932 B is set by the i64 IMDCT path
   on damaged data. Further `#[inline(never)]` splits (as in plans 2–3) trade
   calls for stack; measure both T7 and T3 per split. Done: `stereo::process`
   outlined (`65f32bd`) — measured peak on the 29-file damaged frame subset
   1,848 → 1,800 B at O3 (static chain: `frame_l3` 968 → 920 B frame,
   `long_subband<i64>` 648 B). Outlining `hybrid()` instead raised the chain
   (frame_l3 back to 968 B + hybrid 184 B; measured 2,032 B) — reverted.
   Remaining big frames: `frame_l3` itself (856 B at O3 after the
   `SideInfo`-in-state move, `5739a98`: stack 1,864 → 1,808 B, speed −0.15%)
   and `long_subband<i64>` (648 B); the final 1,024 B gate needs structural
   work in both. Outlining the synthesis loop was assessed by frame
   arithmetic (helper frame ≈ locals moved, chain unchanged or worse on the
   i64 setter) and not tried; the in-place `dct4_18` transpose is in
   (`309a964`: −136/−72 B at a +1,520 B text cost).
6. **T8 size (≤40,960 B).** rodata is now 13,844 B (TABLE_LEN 256 shrink
   landed, −3,840 B) and text 37,272 B frame / 52,792 B stream at `-s`.
   Remaining bundle candidates, each measured poor alone: LUT 13-bit
   packing (−1,006 B for ~+3% Huffman), full memcpy elimination (~536 B,
   hot-copy speed risk). Decide as one bundle against the T3 margin when
   T8 becomes binding; opt-level "z" is unavailable (panic link).

7. **High-word multiplies (ARMv6 `smmul`/`smmla`).** Until 2026-12-15 no build contained one: every
   rotation output cost `smull`, `smlal`, `adds`, `adc`, `lsr`, `orr`. LLVM selects them from safe
   Rust for `((a as i64 * b as i64) >> 32) as i32`, with a following add folded in (`smmla`) and a
   doubled saturating add as `qdadd`. It does not select the rounding forms (`smmulr`, `smmlar`) for
   `+ (1 << 31)`.
   - **Synthesis DCT: done** (`synth.rs` `mulh`): 218,920,075 -> 210,371,515 at 128k (-3.9%),
     262,819,482 -> 254,270,922 at 320k (-3.3%), text -1,316 B O3 / -348 B `-s`. Synthesis error RMS
     0.0037 -> 0.0112 LSB (bound 0.02); worst file 0.2896 -> 0.2898 LSB.
   - **Hybrid i32 lane: done in workstream 8.** In Q26 the worst error was 19.6 units against
     SPEC 5's 16; one guard bit (Q27) brings it inside.

8. **Machine-code pass over the hot loops (2026-12-15).** 210,371,515 -> 162,598,923 at 128k (-22.7%),
   254,270,922 -> 194,531,039 at 320k (-23.5%). Hybrid and Layer I/II were measured first, on
   run 6's code; requantiser, stereo and alias each alone on top of those two; the rest on top of
   all five (128k / 320k):
   - Hybrid i32 lane on `mulh` in Q27: -7.5% / -7.4%. The window product needs no doubling. The i32
     path now takes |x| < 2^26. Worst hybrid error 14.6 Q26 units over 1.04e8 samples (bound 16).
   - Requantiser on the high word of the product, slow path out of line: -5.3% / -8.0%, exact.
   - MS stereo on `mulh`: -3.1% / -0.6%. It was 39 instructions a line.
   - Alias sums rounded at the high word: -2.5% / -2.3%. Two `mulh` per sum break the bound (21).
   - Huffman reads words (`WordReader`), kept in channel 1's idle line buffer: -2.4% / -2.8%.
   - Odd and even subbands in separate loops: -1.6% / -1.4%. One window sum at a time: -1.4% / -1.2%.
     DCT input magnitude by `v ^ (v >> 31)`: -0.8% / -0.6%.
   - Layer I/II code at `optimize(size)`: no speed effect on Layer III, -4.4 KB, so the opt-level 3
     firmware blob fits its slot.
   - **Not taken: the window loop as one `global_asm!` function** (72 instructions per output pair,
     `ldm` of four taps, `smlal`): another -13.7% / -11.3%, needs `unsafe`. Inline `asm!` for the
     sums only gave -4.3% / -3.5%: the compiler spills around it.

9. **Window sums in 32 bits with one-cycle multiplies (2026-12-15, safe Rust).** Judged by estimated
   ARM1176 cycles (DDI 0301H issue and latency figures, single issue, every access a cache hit), not
   by instructions: `smull`/`smlal` take 3 cycles, `smmla` 2, `smlawb`/`smlawt` 1. X is kept in Q22,
   the 12 factors per output that fit 16 bits are packed in pairs, the other 4 stay in Q30.
   - Estimated cycles 269.8M -> 243.9M at 128k (-9.6%), 317.2M -> 291.3M at 320k (-8.2%); `-s` -11.0% /
     -9.6%. Instructions 162.60M -> 161.36M (-0.8%), 194.53M -> 193.29M (-0.6%); `-s` -7.9% / -6.9%.
     Not measured on hardware. Gates run 8 passes: T3 16.13, T4 19.32, T5 23.11; worst file 0.2900
     LSB; `-s` stack 1,780 -> 1,844 B.
   - Code + tables +356 B (O3), +1,048 B (`-s`).
   - Synthesis error RMS 0.0112 -> 0.0145 LSB, max 0.0645 -> 0.0876 over 3.2e7 samples (bound 0.02, 0.1).
   - Rejected on the way, in estimated cycles at 128k: both sums of a pair in one loop +6.0%; the Q22
     rounding merged into the row copy +1.7%; every factor by `smmla` in Q30 257.3M; one set of
     factors for both outputs (mirror symmetry, see the ledger) 262M, as the compiler spills more.

## Rejected experiments (measured, do not retry)

- Rounded high-word products (`(a b + 2^31) >> 32`, then doubled) in the DCT and IMDCT: +2.4% at
  128k. LLVM emits `umull` and sign fix-ups, no `smmulr`.
- LLVM flags (2026-12-15): `-unroll-full-max-count=4` +31%, `-unroll-threshold=100` +18%,
  `-pre-RA-sched=source` +16%; `list-burr`, `-enable-misched=false`, `-misched=ilpmin` no change.
- Window sums in out-of-line functions: one per output +0.6%, per pair +7.7%, per two pairs +15%.
- DCT input rounding as `(v + 2) >> 2` in a separate unshifted path: +2.0% with the path around the
  DCT, no change around the map alone.
- Skipping the zero fill after the last Huffman line: -0.4% at 128k, +0.3% at 320k.
- Taking subbands above the last non-zero line as silent without looking at them: -0.3%, and wrong
  unless it allows for the 8 lines alias reduction adds (`18 sb >= nz + 8`).
- 32-bit accumulators in the window sums (taps in Q27, `smmla`): slower (+0.8%) and over the
  synthesis bound (RMS 0.072 LSB). Superseded by workstream 9: that count was in instructions, and
  Q30 factors fit (no output's |D| sum past 2.73).

- Stereo `mul` power-of-two fast path: +445k instr (checks cost more on the MS
  path than intensity savings repay).
- Huffman `symbol` hoisted 32-bit window: +1.05M instr in `symbol`
  (`peek(bits)` was already efficient; variable shifts cost more).
- Stereo `mul` clamp via `try_from`: identical instruction count (compiler
  emits the same saturation sequence as `clamp`).
- Full `memcpy` elimination bundle (448 B + wrappers): 21 call sites at
  `-s` across `frame_l3`, `decode_channels`, `dct32` (the `[i32; 32]`
  result assignment) and `long_subband`, several of them hot copies the
  compiler inlines optimally at O3. Chunking only the reservoir appends
  measured +248 B text with `memcpy` still linked (other callers remain).
  Deferred to the T8 bundle decision, where the O3 speed cost of chunking
  hot copies can be weighed against the ~536 B total saving. Site-level
  map (2026-12-15): generic-`memcpy` sites sit in inlined reservoir
  appends (frame_l3) and inlined bodies in decode_channels; the rest are
  `memcpy4`/`memcpy8` struct copies (44 B wrappers). Full elimination
  means chunking hot inlined copies for ~450 B net — not pursued unless
  T8 becomes the binding interim constraint (it is reported-only).
- Reservoir `copy_within` → checked byte loop (drops the 968 B
  `compiler_builtins` memmove from the size build): +840k instr (+0.37%,
  ~4–6 instr/byte over the ≤511 B/frame shift). Same poor rate as EXP43
  packing. **Superseded**: the chunked 8-byte-scratch copy recovers the
  saving at +185k instr (+0.08%) — kept (see the reservoir commit).
- opt-level "z" for `release-size`: fails the panic-free link (bounds
  checks the "s" build elides survive at "z"). The size build stays at "s"
  (fat LTO + 1 codegen unit already set).
- Force-inlining `dct32` into `Synth::slot`: +10.0M instr (+4.5%) —
  register allocation across the merged slot+DCT body spills more than
  the call saves. Reverted. (EXP43 nibble packing is also moot at
  TABLE_LEN 256: −128 B for the same +0.42% — superseded by the shrink.)
- Outlining `requantize` out of `decode_channels`: O3 stack +128 B
  (1,808 → 1,936) and +1.15% instructions — the inlining that the
  index-based loop enabled is load-bearing for both. Reverted.
- Truncating DCT input map (drop the round-to-nearest add): `dct32` itself
  −855k instr and precision-identical (gate worst RMS unchanged 0.2896,
  synth §5 bound passes), but inlining reshuffle elsewhere +1.9M — net
  +0.47%. Reverted. (Same reshuffle tax as peek8/sign-bit.)
- Flushed-silence slot skip (zero-run ≥16 → emit zeros, skip DCT+window):
  measured **0** flushable slots in both gate music files (82% only in the
  clicks fixture, which is not speed-gated). Not implemented.
- `alias()` all-zero-boundary skip: +90k/+27k instr on 128k/320k profiles
  (no all-zero boundaries below `nz` in practice; check overhead only).
  Reverted.
- Per-band pow2-factor specialization in the intensity loop (exact shift
  forms for 0/ONE/2^31/2^30 factors, branched per band): **zero** measured
  effect on either music profile (identical instruction counts — the
  excerpts carry almost no intensity-coded bands) for +452 B text.
  Reverted; correctness was verified (precision gate pass) so the forms
  are available if intensity-heavy content ever profiles hot.
- Batched Huffman sign reads (`value()` linbits+sign in one read, `quad()`
  signs from one `peek(4)`): +0.97% at 128k (the unconditional peek per
  quad, including empty ones, costs more than the per-sign reads it
  replaces; −0.04% at 320k). Reverted. (320k profile also shows the short
  path at ~2% — not worth in-place work there.)
- `BitReader::read_bit` fast sign read in `huffman::value`/`quad`:
  +131k instr net (+0.06%) — `peek(1)` was already specialised by the
  compiler; the reshuffle absorbed the local gain. Reverted.
- `BitReader::peek8` 2-byte fast path for `huffman::symbol` (all LUT peeks
  ≤8 bits): first version lacked the window mask (caught by
  `intensity_top_band_end_to_end`); fixed, it measured −38k instr net
  (−0.02%, `symbol` −1.9M absorbed by inlining reshuffle) for +284 B text.
  Reverted.
- Index-based `requantize` band loops (put closure → indexed `get` loop):
  +1.77M instr (+0.80%) and +1,108 B `-s` text — the zip/take/skip chain
  with the out-of-line closure was better here (contrast `decode_channels`,
  where indexing won −1.40% by enabling inlining). Reverted.
- In-place DCT-II-32 graph (butterfly + reversed-h DCT-IV + shuffle):
  arithmetic identical (Lin graph test passed), `-s` stack peak −104 B and
  `-s` text −328 B, but O3 `dct32` +165,456 instr (+0.07% total — memory
  traffic replaces register-resident arrays). Rejected on speed; revisit
  if the `-s` slot chain (`dct32` frame 712 B) ever becomes the T7 setter.
  The O3 setter at 1,864 B is the `decode_channels` → `requantize` chain.
- Synthesis window tap pairing/factoring: exact ± pair analysis over the
  `W` taps (512-mult FIR) finds **zero** cross-output coincidences
  (`w0=±w1`, `w0=±w3`, … per (j,m)) and within-output pairs only for
  `out_0` (e-taps symmetric, o-taps antisymmetric in m). The `out_0`
  factoring measured −137,880 instr (−0.06%) for +560 B of `-s` text —
  reverted as a poor trade.
  **Correction (2026-12-15):** that analysis only compared equal m. The
  factors of `out_(32−j)` are those of `out_j` at 7 − m (a ones negated),
  exactly, for all 15 pairs. It halves the factors to load, not the
  products; in safe Rust it lost to extra spills (workstream 9).
- Outlining `dct4_18` (`#[inline(never)]`): measured stack peak on the
  damaged subset **rises** in both builds (−s 2,012 → 2,172 B, O3 1,800 →
  2,052 B, both over the 2,048 B interim gate) — caller frames grow and both
  frames stay live across the call. Same failure as outlining `hybrid()`
  (2,032 B). Only `stereo::process` outlining helped (disjoint locals).
  `long_subband<i64>` at `-s` is 832 B (vs 648 B at O3) and `dct32` 712 B
  (vs 280 B): the `-s` peak chain is frame-bound in the IMDCT locals
  themselves, so T7 needs data-structure change (e.g. in-place IMDCT
  buffers), not call splits.
- Eliminating `WIN62`/`ROT62` (1,552 B) by widening `WIN31`/`ROT31` ×2^31:
  not exact — the Q62 values are independently rounded and differ from the
  widened Q31 values by up to 2^30 Q62 ulps (96 of 144 WIN entries). Using
  Q31 constants in the i64 IMDCT lane injects per-rotation errors up to
  ~6 Q26 units at extreme magnitudes, against §5 hybrid's RMS ≤ 2.5 /
  max ≤ 20 Q26 bound. Rejected on precision analysis; revisit only with
  measured §5 margins.
- `EXP43` nibble packing (−512 B rodata): +956,956 instr (+0.42%, all in
  requantize) on the 128k profile. Kept in reserve for the T8 milestone;
  not worth it while speed gates are further from target than size.
- Accumulator `BitReader` (u64 refill instead of 5-byte `peek` reloads):
  +13.3M instr (+5.9%) and +5.9 KiB text on ARM — fill/skip overhead per read
  exceeds the reload saved; the stateless 5-byte `peek` is better on ARM1176.
- Hybrid `win()` row-slice restructure (hoist `w.min`/`i.min` clamps):
  identical instruction count (O3 already hoists/CSEs them; loop ranges prove
  `i < 36`). Direct `y[2*m]` indexing in `dct4_18` fails the panic-free
  link at opt-level "s" (bounds check not elided there) — keep `get_mut`.
  The rotation-entry restructure (`9077ae9`, −0.17%) did pay.
- minimp3's synth/IMDCT: float + SIMD (`f4` vectors) — not transferable under
  SPEC §3's no-float rule for `mp3nav-core`.

## Verification protocol (per optimization)

1. Host: `cargo test --locked --workspace`, `tools/precision.py`
   (PRECISION GATE PASS), `tools/stream_checks.py`, `tools/work_checks.py`.
2. ARM: `tools/arm/build_arm.py` (panic link proof, sizes) + profile delta on
   `music_128k_stereo` (and 320k for T4) via `target/arm/profile.py`.
   Optimizations that regress total instructions are reverted with the
   numbers recorded in the commit message.
3. Bit-exactness: optimizations that only reorder exact integer arithmetic
   must produce identical PCM hashes on the gates' file sets; anything that
   changes rounding must re-pass §5's per-stage host bounds and T1/T2.
4. Milestones: full `tools/arm/gates.py --require-music` and the replay gate
   at each workstream boundary; T3/T4/T5/T7/T8 recomputed and recorded in
   README's measured tables.
