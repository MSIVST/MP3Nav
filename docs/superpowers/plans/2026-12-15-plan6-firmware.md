# MP3Nav-RS Plan 6: Firmware Integration

**Goal (SPEC §9 row 6):** MP3Nav-RS as the MP3 decoder in the Garmin firmware
(the user's ARM1176 device project at `C:\.Claude_Garmin`), tested on the unit.

**Status 2026-12-15:** the firmware blob builds and passes the Garmin on-stack
emulation test (below). Remaining: the on-unit listening/loading test with the
actual device. The Rockbox mapping that follows was superseded by the Garmin
harness discovery — the blob integrates through MP3Nav's own stream API
(`mp3nav_open/read/seek` + run-on-stack variants), which MP3Nav-RS mirrors
ABI-for-ABI (`crates/mp3nav-ffi/include/mp3nav_rs.h` vs the C `mp3nav.h`:
identical callback struct, enums, signatures).

## Blob build and emulation test (done, `tools/fw/`)

- `tools/fw/build_blob.py`: compiles the Garmin harness
  (`scripts/mp3nav_fw/harness.c`, Thumb, `-Os`, soft-float,
  `-mno-unaligned-access`) against MP3Nav-RS headers (copied to the C names)
  and links `libmp3nav_ffi.a` (release-size) with `harness.ld` at
  0x60000000: image 66,324 B (text ~51,864 + rodata ~13,106 in the stream
  build), `harness_main` entry, bss ~4.6 KiB.
- `tools/fw/run_onstack_rs.py`: adapted from the Garmin `run_onstack.py`
  (Fuji v4.10 firmware under Unicorn, run-on-stack routine at 0x00485F98).
  Records MP3Nav-RS PCM baselines (`tools/fw/mp3nav_pcm_rs.json`, 18 fixtures)
  and verifies: direct == recorded, run-on-stack == direct, seek consistency
  (direct == on-stack PCM after seek), stack guards/limit restored, and
  (with `MP3NAV_CHECK_ALIGNMENT=1`) zero unaligned accesses.
- **Result 2026-12-15: ONSTACK TEST OK** on all 18 fixtures; peak private
  stack 1,884 B of 16 KiB, task stack 152 B of 2 KiB in on-stack mode;
  direct-mode stack 1,844 B of 64 KiB. PCM differs from the C MP3Nav
  baselines in last-bit rounding only (different synthesis rounding; our
  precision gate vs FFmpeg is the accuracy reference, worst RMS 0.2896).

Remaining for Plan 6 exit: load the blob into the Garmin firmware build for
the unit and run the listening/loading test on hardware (needs the device;
the emulation path above is the pre-flight check).

## Rockbox mapping (superseded research)

The sections below were written before the Garmin harness was identified;
they remain accurate for upstream Rockbox master but are not the integration
path. Clean-room note: only caller-side glue and build files were read
(`mpa.c`, `libmad.make`, codec makefiles); no libMAD decoder sources were
consulted (SPEC §2).

## Current Rockbox structure (upstream master)

- MPEG audio decoding lives in the `mpa` codec plugin:
  `lib/rbcodec/codecs/mpa.c`, built by `lib/rbcodec/codecs/codecs.make`
  (`$(CODECDIR)/mpa.codec : $(CODECDIR)/libmad.a $(CODECDIR)/libasf.a`).
- `libmad.a` is built from `lib/rbcodec/codecs/libmad/SOURCES` by
  `libmad.make` (plus a second `-DMPEGPLAYER` build, `libmad-mpeg.a`, for the
  mpegplayer plugin).
- `mpa.c` drives libMAD through `mad_stream_*` / `mad_frame_*` / `mad_synth_*`
  with file-static `mad_stream`/`mad_frame`/`mad_synth` structs (IBSS),
  `frame.overlap`/`sbsample` buffers supplied by the glue, and a COP synth
  thread on multi-core targets (`MPA_SYNTH_ON_COP`: PP5022/PP5024).
- Playback machinery used: `ci->request_buffer` / `advance_buffer` /
  `seek_buffer` (byte-stream), `ci->pcmbuf_insert` (non-interleaved PCM),
  `ci->configure` (frequency, stereo mode, sample depth
  `MAD_F_FRACBITS` = 28), `ci->set_elapsed`, `ci->get_command`
  (HALT / SEEK_TIME), plus ASF-wrapped MP3 (`is_asf_stream` packet reader in
  the glue) and per-layer latency compensation
  `mpeg_latency = {0, 481, 529}` against encoder `lead_trim`/`tail_trim`.

## MP3Nav-RS surface available for the swap

- Build: `cargo +nightly build -p mp3nav-ffi --profile release-size
  --target armv6-none-eabi -Z build-std=core` produces `libmp3nav_ffi.a`
  (756 KiB archive; linked decoder text+rodata 37,272 + 13,844 B at `-s`
  after `--gc-sections`, per `tools/arm/build_arm.py` link maps — the Rockbox
  link must use comparable section GC or the archive's unused sections will
  inflate the plugin).
- Frame API (`include/mp3nav_rs_frame.h`): `mp3nav_frame_memsize/init/reset/
  decode/decode_onstack`. Decoder state 22,440 B (T6), caller-owned memory.
- Stream API (`include/mp3nav_rs.h`): `mp3nav_memsize(window)`, `open` /
  `open_memory`, sample-accurate `seek`/`tell`, `read`, `channels`, `rate`,
  `duration`, `close`, plus on-stack variants. This maps naturally onto
  Rockbox's seek-by-time + buffer callbacks: byte seeks/TOC estimation stay
  in the glue (existing `get_file_pos` logic), sample-exact positioning is
  done by `mp3nav_seek`.

## Integration options

### Option B (recommended): rewrite the `mpa.c` glue on the stream API

Replace the libMAD calls inside `mpa.c` with `mp3nav_*` calls, keeping all
Rockbox-facing machinery (codec entry, command loop, elapsed/TOC seek math,
ASF packet feeding, lead/tail trim accounting):

- `init_mad()` → allocate stream state (`mp3nav_memsize(WINDOW)` from
  codec_malloc or a static buffer; WINDOW sized to the target's codec RAM —
  the bench harness uses 4096; IBSS placement must be checked against the
  target's `.bss`/IRAM budget: Decoder 22,440 B + stream window + fixed
  overhead).
- `mad_stream_buffer` + `mad_frame_decode` loop → `mp3nav_read` into a
  small stereo staging buffer, then `ci->pcmbuf_insert` (de-interleave if
  WAV-style interleaved output is produced; check `mp3nav_read` layout).
- Seeks: keep `get_file_pos` byte estimation, then `mp3nav_seek(sample)`;
  on `CODEC_ACTION_SEEK_TIME` re-open/seek instead of `init_mad()`.
- COP synth thread (`MPA_SYNTH_ON_COP`, PP5022/PP5024 only): our decode is
  fused decode+synthesis, so the split-thread design does not map. For
  those targets either run the whole decode on the COP thread (thread =
  decoder, main CPU only inserts PCM) or keep libMAD there. The ARM1176
  targets in SPEC §1 are single-core for this purpose; decide per target.
- MPEGPLAYER (`libmad-mpeg.a`): initially untouched (still libMAD); port
  only if the v46 scope includes mpegplayer.
- Latency: `mpeg_latency[2] = 529` is libMAD's. Our decoder aligns
  sample-exact with FFmpeg float decode (lag 0 on all precision fixtures),
  i.e. standard synthesis delay; verify on-unit with a gapless click track
  (encoder delay + decoder delay vs `lead_trim`) and adjust the table if
  the measured delay differs.

### Option A (not recommended): libMAD-ABI shim

Reimplement the `mad.h` API (struct layouts included) over MP3Nav-RS so
`mpa.c` is untouched. Rejected: struct-ABI replication of libMAD is exactly
the clean-room-sensitive surface SPEC §2 excludes, the COP synth split has
no counterpart in the fused frame API, and `mad_stream` error/next_frame
semantics would need emulation of libMAD's sync/error recovery behaviour.

## Build checklist (when tree + unit available)

1. Vendor `libmp3nav_ffi.a` (release-size, armv6-none-eabi) into the tree;
   add a makefile rule mirroring `libmad.make` (archive rule +
   `$(CODECDIR)/libmp3nav.a`), compiled with the target's `CODECFLAGS`
   compatibility flags check (`-marm`/`-mtune=arm1176jzf-s` as the target
   sets; our bench uses `armv6-none-eabi` soft-float — confirm the target
   ABI (EABI softfp vs soft) matches: Rockbox ARM targets build with
   `-mfloat-abi=soft` historically; verify against the v46 target's flags
   before assuming the archive links).
2. Rewrite `mpa.c` glue per Option B; keep ASF path byte-identical.
3. Codec plugin size check: `mpa.codec` must fit the codec loader's plugin
   memory limit for the target (watch IRAM/.bss: Decoder 22,440 B static or
   codec_malloc, stream window, staging buffers).
4. On-unit tests: MP3 (CBR/VBR, joint/MS/intensity, mono), Layer I/II
   files, ASF-wrapped MP3, seek accuracy (TOC + no-TOC), gapless length
   (lead/tail trim), resume-after-seek, and a long-play stability run
   (our §7 bounded-work guarantees were verified in emulation; confirm no
   watchdog/reset on pathological files from the malformed set).
5. Listening test vs the MP3Nav build (the SPEC exit criterion).

## Open questions for the v46 tree

- Exact target(s) under "v46" (CONFIG_CPU / IRAM budget / COP or not):
  upstream master still carries `samsung`, `imx31`, `tms320dm320` etc.;
  SPEC §1 targets ARM1176 emulation only, so confirm the fork's target.
- Whether the fork's MP3Nav already changed `mpa.c` glue (its callbacks or
  error handling may differ from upstream master mapped here).
- Plugin memory ceiling for `mpa.codec` on that target.
