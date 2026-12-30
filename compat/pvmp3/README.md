# PacketVideo `pvmp3` Drop-In Compatibility Shim

Clean-room C99/C11 adapter exposing PacketVideo OpenCORE's 4-function `pvmp3` frame API over
MP3Nav-RS (`crates/mp3nav-ffi/include/mp3nav_rs_frame.h`).

## Files

- `pvmp3_compat.h` — standalone header defining `tPVMP3DecoderExternal`, `ERROR_CODE`, and:
  - `pvmp3_decoderMemRequirements(void)`
  - `pvmp3_InitDecoder(tPVMP3DecoderExternal *pExt, void *pMem)`
  - `pvmp3_framedecoder(tPVMP3DecoderExternal *pExt, void *pMem)`
  - `pvmp3_resetDecoder(void *pMem)`
- `pvmp3_compat.c` — zero-heap, zero-static, zero-float implementation wrapping `mp3nav_rs_frame.h`.
- `test_pvmp3_compat.c` — host verification suite (bit-identical PCM vs `mp3nav_frame_decode` across
  Layers I–III in whole-buffer and 512-byte chunked refill modes, mid-stream reset/silence framing,
  `OUTPUT_BUFFER_TOO_SMALL`, alignment/null guards, and junk forward progress).
- `verify.py` — automated host + ARM1176 (`-marm` / `-mthumb`, direct + on-stack) build & test runner.

## Quick Integration

1. Build `mp3nav-ffi` for your target:
   - Bare-metal ARM1176:
     ```sh
     RUSTFLAGS="-C target-cpu=arm1176jzf-s" cargo +nightly build --locked -p mp3nav-ffi --release --target armv6-none-eabi -Z build-std=core
     ```
   - Host/desktop (`x86_64` / `aarch64`):
     ```sh
     cargo build --locked --release -p mp3nav-ffi
     ```
2. Compile `compat/pvmp3/pvmp3_compat.c` with `-Icrates/mp3nav-ffi/include -Icompat/pvmp3` and link
   against `libmp3nav_ffi.a` (or `mp3nav_ffi.lib`).
3. Include `"pvmp3_compat.h"` in your host code.

## Optional Compile-Time Flags

| Macro | Default | Purpose |
|---|---|---|
| `MP3NAV_PVMP3_RUN_ON_STACK` | unset | Function-pointer expression (`mp3nav_run_on_stack_fn`) to run decoding on an embedded private stack inside `pMem`. Useful on RTOS/bare-metal targets with tiny (< 2 KiB) task stacks. |
| `MP3NAV_PVMP3_RUN_ON_STACK_EXTERN` | unset | Declares `extern void <name>(...)` and sets `MP3NAV_PVMP3_RUN_ON_STACK` to it (e.g., `-DMP3NAV_PVMP3_RUN_ON_STACK_EXTERN=run_on_stack` with `tools/arm/start.S`). |
| `MP3NAV_PVMP3_STACK_WORDS` | `1024` (4 KiB) | Private stack size in 32-bit words when on-stack mode is enabled. |
| `MP3NAV_PVMP3_DROP_TRUNCATED` | `0` | `0`: streaming-safe — leaves trailing partial frame unconsumed on `NO_ENOUGH_MAIN_DATA_ERROR` so the host can compact & refill without dropping frames. `1`: consumes remaining bytes on truncated input (for pre-synced single-frame hosts). |
| `MP3NAV_PVMP3_SILENCE_ON_BAD` | `1` | `1`: valid-header frames that cannot decode (e.g., empty bit reservoir right after seek) output one frame of silence (`NO_DECODING_ERROR`) to keep host timing frame-exact. `0`: returns `NO_ENOUGH_MAIN_DATA_ERROR`. |

## Differences vs Stock OpenCORE `pvmp3`

- **Layers I and II supported:** MPEG-1/2/2.5 Layers I, II and III decode instead of returning `UNSUPPORTED_LAYER`.
- **Precision:** ~0.290 LSB RMS vs FFmpeg float (at the 16-bit rounding floor).
- **Safety:** 100% safe-Rust decoder core (`#![forbid(unsafe_code)]`, panic-free ARM link); immune to stock `pvmp3`'s 48 kHz short-block scratch overflow.
- **Forward progress:** `inputBufferUsedLength` always advances on corrupt frames, preventing host spin loops.
- **Equalizer:** `equalizerType` is accepted for ABI compatibility and ignored (flat output).
- **Binary layout on 32-bit targets:** `_Static_assert` verifies `sizeof(tPVMP3DecoderExternal) == 0x34`, `num_channels` at `+0x18`, `outputFrameSize` at `+0x24`, and `pOutputBuffer` at `+0x30`.

## Running Verification

```sh
python -P compat/pvmp3/verify.py
```
