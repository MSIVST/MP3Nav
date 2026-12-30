# MP3Nav

<p align="center">
  <img src="https://i.imgur.com/GyAgAnL.png" alt="Logo" width="400">
</p>

A fast, memory-safe, zero-dependency MPEG audio decoder (Layers I, II, and III) and standalone CLI
player written in pure Rust. Dual-licensed under **MIT OR Apache-2.0**.

MP3Nav was built clean-room to replace aging C and GPL decoders in bare-metal ARM firmware, and
works just as well in embedded devices, C/C++ applications, Rust libraries, and desktop pipelines.

---

## Why Use MP3Nav?

Most MP3 decoders force a trade-off between safety, licensing, footprint, and real-world file
compatibility. MP3Nav aims to avoid those trade-offs:

- **Memory-safe & panic-free:** The decoder core (`mp3nav-core`) is `#![no_std]` and
  `#![forbid(unsafe_code)]` with zero heap allocations, zero floating point, zero mutable globals,
  and a link-time proof that no panic path reaches bare-metal ARM targets.
- **Complete real-world playback, not just raw frames:** The Stream API handles ID3v2/ID3v1/APEv2
  tags, LAME and Apple `iTunSMPB` gapless trimming, Xing/Info/VBRI seeking, opt-in zero-allocation
  sample-exact VBR indexing, `50/15 µs` & `CCITT J.17` de-emphasis, and optional packet-loss
  concealment.
- **Reference-grade accuracy at embedded speed:** Matches FFmpeg's floating-point output to the
  16-bit rounding floor (`0.290 LSB` RMS, `≤ 1 LSB` typical max), runs within ~10% of hand-tuned
  ARM assembly Helix in pure safe Rust, and uses ~22 KB of state (~1.3 KB stack).
- **Hardened against hostile & damaged files:** Proven linear-time bounded work on arbitrary junk,
  40+ million fuzz executions with zero crashes, and **230/230 (100%)** pass rate on every
  non-free-format, non-mp3PRO test in the 240-file HydrogenAudio decoder matrix (**96.25%** overall).
- **Easy migration:** Clean C11/C++11 headers (`mp3nav.h`, `mp3nav_frame.h`), a zero-dependency
  drop-in PacketVideo `pvmp3` compatibility shim (`compat/pvmp3/`), and a ready-to-use `mp3nav` CLI
  player/decoder.

### How It Compares

| | **MP3Nav** | **minimp3** | **libMAD / Rockbox** | **Helix** | **OpenCORE pvmp3** | **mpg123 / FFmpeg** |
|---|---|---|---|---|---|---|
| **License** | MIT / Apache-2.0 | CC0 | GPLv2 | RPSL / proprietary | Apache-2.0 (unmaintained) | LGPL / GPL |
| **Memory safety** | 100% safe Rust core | C | C (historic CVEs) | C + ARM asm | C (known 48 kHz bug) | C + asm |
| **Zero-alloc / `no_std` / no FPU** | Yes | Header-only C (float or int) | Integer C | Integer C/asm | Integer C | Heavy / dynamic |
| **Layers I, II & III** | Yes (I, II, III) | III (+ partial I/II) | Yes (I, II, III) | III only | III only | Yes (I, II, III) |
| **Gapless (LAME + `iTunSMPB`)** | Both built in | External | External | External | External | mpg123 (LAME) / FFmpeg (both) |
| **De-emphasis (`50/15` & `J.17`)** | Auto + force/off | Ignored | Ignored | Ignored | Ignored | Ignored |
| **16-bit accuracy** | ~0.29 LSB (Annex A) | ~0.29 LSB | ~1–3 LSB (Rockbox) | ~0.3–1 LSB | ~0.3–1 LSB | ~0.29 LSB |
| **Best fit** | Embedded, firmware, safe C/Rust apps, lightweight CLI | Minimal single-header C | Legacy GPL projects | Legacy ARMv5E asm | Replaced by MP3Nav `compat/pvmp3/` | Full desktop / multi-codec / free-format / mp3PRO |

> **When to pick something else:** If you need free-format bitrates (bitrate index 0), proprietary
> mp3PRO SBR high-band decoding, or dozens of non-MPEG audio codecs in one library, use **FFmpeg**
> or **mpg123**.

---

## Quick Start

### 1. Command-Line Player & Decoder (`mp3nav`)

```sh
cargo build --locked --release -p mp3nav-play
```

- **Windows:** Drag and drop `.mp3`/`.mp2`/`.mp1` files or folders onto `mp3nav.exe` for instant
  playback with keyboard controls and 7 real-time terminal visualizers.
- **Scripting & pipelines (Windows, Linux, macOS):**

```sh
mp3nav --info --json song.mp3            # print ID3 tags & stream metadata as JSON
mp3nav -w out.wav song.mp3               # decode to 16-bit PCM WAV ('-' for stdout)
mp3nav -q -s song.mp3 > out.pcm          # decode to raw 16-bit LE PCM (s16le)
mp3nav --plc --deemphasis auto song.mp3  # enable packet-loss concealment / de-emphasis
```

See [crates/mp3nav-play/README.md](crates/mp3nav-play/README.md) for all CLI flags, visualizers,
and `-R/--remote` protocol commands.

### 2. Embedding in C / C++ (Recommended: Stream API)

Use [`mp3nav.h`](crates/mp3nav-ffi/include/mp3nav.h) for files, buffers, and live streams:

```c
#include "mp3nav.h"

void *mem = malloc(mp3nav_memsize(MP3NAV_DEFAULT_WINDOW)); /* 8-aligned; zero internal malloc */
mp3nav_stream *s = NULL;
if (mp3nav_open_memory(&s, mem, mp3nav_memsize(MP3NAV_DEFAULT_WINDOW), data, len) == MP3NAV_OK) {
    short pcm[MP3NAV_MAX_FRAME * 2];
    int n;
    while ((n = mp3nav_read(s, pcm, MP3NAV_MAX_FRAME)) > 0) {
        output_audio(pcm, n, mp3nav_channels(s), mp3nav_rate(s));
    }
    mp3nav_close(s);
}
free(mem);
```

- Need **sample-exact VBR seeking** without heap allocation? Pass a caller-allocated
  `mp3nav_seek_entry[]` array to `mp3nav_build_index()` and seek with `mp3nav_seek_indexed()`.
- Need **raw frame-by-frame decoding** (e.g., RTP, MP4, MPEG-TS, or firmware)? Use
  [`mp3nav_frame.h`](crates/mp3nav-ffi/include/mp3nav_frame.h).
- Replacing **PacketVideo OpenCORE `pvmp3`**? Drop in [`compat/pvmp3/`](compat/pvmp3/README.md).

### 3. Embedding in Rust

Add `crates/mp3nav-core` directly: `#![no_std]`, zero dependencies, zero `unsafe`. Use
`mp3nav_core::stream::Stream` for full container/gapless/seek support, or
`mp3nav_core::decoder::Decoder` for raw frames.

### Embedded & ARM Compatibility

MP3Nav needs **~22.5 KB** state (frame API) or **~36.4 KB** (stream API with 8 KB window) plus
**~1.3 KB** stack and **~60–82 KB** code+rodata, and has no strict-alignment violations
(`+strict-align` clean). Any **ARMv4T+** chip with enough RAM, flash, and clock speed (roughly
~40–60 MHz+ for real-time 128 kbps MP3 on ARM7TDMI, less on ARMv5TE/v6+) should run it unmodified.

---

## Format Coverage

- **Supported:** MPEG-1, MPEG-2, and MPEG-2.5; Layers I, II, and III; CBR, VBR, and ABR; Mono,
  Stereo, Joint Stereo (MS + Intensity), and Dual Channel; ID3v1, ID3v2.2/2.3/2.4, and APEv2 tags;
  Xing/Info, VBRI, LAME, and Apple `iTunSMPB` gapless playback; `50/15 µs` & `CCITT J.17`
  de-emphasis (auto/off/force); CRC status reporting; mid-stream start recovery; optional PLC.
- **Intentionally omitted:** Free-format bitrates (bitrate index 0) and proprietary mp3PRO SBR.

---

## Documentation

| Document | Contents |
|---|---|
| [`Technicals.md`](Technicals.md) | Architecture, ARM1176 benchmarks, memory/stack budgets, fuzzing & soak results, C ABI details, and build/test gates |
| [`PROVENANCE.md`](PROVENANCE.md) | Clean-room provenance for every table, algorithm, and reference tool |
| [`spec/SPEC.md`](spec/SPEC.md) | Normative specification, clean-room rules (§2), and target gates |
| [`crates/mp3nav-play/README.md`](crates/mp3nav-play/README.md) | Standalone `mp3nav` CLI player, visualizers, and remote-control guide |
| [`compat/pvmp3/README.md`](compat/pvmp3/README.md) | Drop-in PacketVideo `pvmp3` C compatibility shim integration guide |
| [`docs/bounded-work.md`](docs/bounded-work.md) | Formal linear-time work bounds and zero-run invariants |
| [`HANDOFF.md`](HANDOFF.md) | Current development ledger, firmware integration status, and optimization notes |

---

## Credits & Acknowledgements

MP3Nav stands on the shoulders of open standards, public-domain reference work, DSP research, and
community test infrastructure:

- **Standards:** ISO/IEC 11172-3 (MPEG-1 Audio), ISO/IEC 13818-3 (MPEG-2 LSF Audio), IEC 60908
  (`50/15 µs` de-emphasis), and ITU-T Recommendation J.17 (`CCITT J.17`).
- **Public-domain clean-room table references:** **PDMP3** by Brad Conroy
  ([`technosaurus/PDMP3`](https://github.com/technosaurus/PDMP3), Unlicense) and **minimp3** by
  `lieff` ([`lieff/minimp3`](https://github.com/lieff/minimp3), CC0-1.0) for cross-checking standard
  Huffman, scalefactor band, and synthesis tables, alongside Krister Lagerström's master's thesis on
  MP3 decoding.
- **DSP algorithms:** P. Duhamel, Y. Mahieux, and J. P. Petit (IEEE ICASSP 1991) for the fast
  DCT-IV / IMDCT via complex DFT, and K. R. Rao & P. Yip (*Discrete Cosine Transform*, 1990) for
  recursive DCT-II decomposition.
- **Testing, benchmarks & inspiration:** The **HydrogenAudio** MP3 decoder test suite
  (`src.hydrogenaudio.org`), **FFmpeg** and **TwoLAME** (`libtwolame`) used as black-box test
  references, **Unicorn Engine** (ARM1176 emulation), **libFuzzer** / `cargo-fuzz`, and the classic
  decoders that established the precision, speed, and embedded benchmarks MP3Nav was measured
  against (**minimp3**, **Helix**, **libMAD / Rockbox**, **mpg123**, and **PacketVideo OpenCORE
  `pvmp3`**).

Every table, formula, and tool origin is documented line by line in [`PROVENANCE.md`](PROVENANCE.md).
**Clean-room rule:** decoder code is written strictly from ISO standards and the public-domain
sources listed in [`spec/SPEC.md`](spec/SPEC.md) §2 — please read §2 before contributing.

---

## License

Dual-licensed under either **MIT** ([`LICENSE-MIT`](LICENSE-MIT)) or **Apache-2.0**
([`LICENSE-APACHE`](LICENSE-APACHE)), at your option.
