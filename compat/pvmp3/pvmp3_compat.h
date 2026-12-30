/*
 * Clean-room PacketVideo OpenCORE pvmp3 drop-in compatibility interface
 * backed by MP3Nav-RS (crates/mp3nav-ffi/include/mp3nav_rs_frame.h).
 *
 * License: MIT OR Apache-2.0.
 *
 * Public contract:
 *   - pvmp3_decoderMemRequirements(): bytes caller must allocate for pMem.
 *   - pvmp3_InitDecoder(pExt, pMem):  initializes decoder in caller's pMem.
 *   - pvmp3_framedecoder(pExt, pMem): decodes next frame from pInputBuffer
 *     at offset inputBufferUsedLength into pOutputBuffer (capacity in shorts
 *     passed in outputFrameSize; shorts written returned in outputFrameSize).
 *   - pvmp3_resetDecoder(pMem):       drops bit reservoir and filter state.
 *
 * Intentional improvements over stock pvmp3:
 *   - Decodes MPEG-1, 2 and 2.5 Layers I, II and III (not Layer III only).
 *   - Annex A rounding precision (~0.290 LSB RMS vs FFmpeg float).
 *   - Immune to 48 kHz short-block scratch overflow; 100% safe-Rust core.
 *   - Guaranteed forward progress on corrupt input (no spin loops).
 *
 * Optional compile-time configuration (define when compiling pvmp3_compat.c):
 *   - MP3NAV_PVMP3_RUN_ON_STACK:
 *       Function pointer expression of type mp3nav_run_on_stack_fn. When set,
 *       pMem embeds a private stack of MP3NAV_PVMP3_STACK_WORDS 32-bit words
 *       and decoding runs through mp3nav_frame_decode_onstack().
 *   - MP3NAV_PVMP3_RUN_ON_STACK_EXTERN:
 *       External symbol name with signature
 *         void fn(mp3nav_job_fn, void *, void *, unsigned long)
 *       Automatically declares the extern and sets MP3NAV_PVMP3_RUN_ON_STACK.
 *   - MP3NAV_PVMP3_STACK_WORDS:
 *       Private stack size in 32-bit words when on-stack mode is enabled
 *       (default: MP3NAV_ONSTACK_WORDS = 1024 words = 4 KiB).
 *   - MP3NAV_PVMP3_DROP_TRUNCATED (0 or 1, default 0):
 *       0 (default, streaming-safe): on truncated frame, inputBufferUsedLength
 *         advances only past leading junk so the host can compact the partial
 *         frame and refill without losing a frame across chunk boundaries.
 *       1 (pre-synced single-frame hosts): consumes all remaining bytes on
 *         truncated input and returns NO_ENOUGH_MAIN_DATA_ERROR.
 *   - MP3NAV_PVMP3_SILENCE_ON_BAD (0 or 1, default 1):
 *       1 (default): valid-header frames that cannot decode (e.g., reservoir
 *         empty immediately after seek, or corrupt payload) output one frame
 *         of zeroed PCM and return NO_DECODING_ERROR to preserve frame timing.
 *       0: returns NO_ENOUGH_MAIN_DATA_ERROR while still advancing past the frame.
 */
#ifndef MP3NAV_PVMP3_COMPAT_H
#define MP3NAV_PVMP3_COMPAT_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifndef MP3NAV_PVMP3_NO_ERROR_CODE_TYPEDEF
typedef enum {
    NO_DECODING_ERROR         = 0,
    UNSUPPORTED_LAYER         = 1,
    NO_ENOUGH_MAIN_DATA_ERROR = 11,
    OUTPUT_BUFFER_TOO_SMALL   = 13
} ERROR_CODE;
#endif

/*
 * External I/O parameter block.
 * On 32-bit ILP32 targets (such as ARM1176), field offsets match the binary
 * layout expected by legacy pvmp3 firmware callers:
 *   +0x00 pInputBuffer             +0x1A version (0=MPEG-1, 1=MPEG-2, 2=MPEG-2.5)
 *   +0x04 inputBufferCurrentLength +0x1C samplingRate (Hz)
 *   +0x08 inputBufferUsedLength    +0x20 bitRate (kbit/s)
 *   +0x0C CurrentFrameLength       +0x24 outputFrameSize (in: cap shorts; out: written)
 *   +0x10 equalizerType            +0x28 crcEnabled
 *   +0x14 inputBufferMaxLength     +0x2C totalNumberOfBitsUsed
 *   +0x18 num_channels             +0x30 pOutputBuffer
 */
typedef struct tPVMP3DecoderExternal {
    uint8_t  *pInputBuffer;
    int32_t   inputBufferCurrentLength;
    int32_t   inputBufferUsedLength;
    int32_t   CurrentFrameLength;
    int32_t   equalizerType;
    int32_t   inputBufferMaxLength;
    int16_t   num_channels;
    int16_t   version;
    int32_t   samplingRate;
    int32_t   bitRate;
    int32_t   outputFrameSize;
    int32_t   crcEnabled;
    int32_t   totalNumberOfBitsUsed;
    int16_t  *pOutputBuffer;
} tPVMP3DecoderExternal;

uint32_t   pvmp3_decoderMemRequirements(void);
void       pvmp3_InitDecoder(tPVMP3DecoderExternal *pExt, void *pMem);
ERROR_CODE pvmp3_framedecoder(tPVMP3DecoderExternal *pExt, void *pMem);
void       pvmp3_resetDecoder(void *pMem);

#ifdef __cplusplus
}
#endif

#endif /* MP3NAV_PVMP3_COMPAT_H */
