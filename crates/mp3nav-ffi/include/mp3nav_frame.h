/* MP3Nav frame API (spec/SPEC.md section 6).
 * mp3nav_frame_decode decodes the first valid frame at or after in (junk before it skipped),
 * writes interleaved PCM and returns samples per channel (> 0) or a negative code. *used is
 * always set, and is >= 1 for every result except TRUNCATED and ARG. info (if not null) is filled
 * for every result > 0. 2 x 1152 shorts of capacity always suffice.
 * License: MIT OR Apache-2.0. */
#ifndef MP3NAV_FRAME_H
#define MP3NAV_FRAME_H

#include <stddef.h>
#include "mp3nav_onstack.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct mp3nav_frame_dec mp3nav_frame_dec;
/* layer: 1, 2 or 3. version: 0 = MPEG-1, 1 = MPEG-2, 2 = MPEG-2.5 (see the Rust FrameInfo). */
typedef struct { int channels; long rate; unsigned long bitrate; int layer; int version; } mp3nav_frame_info;
#define MP3NAV_FRAME_TRUNCATED (-1)  /* no whole frame in avail; *used = bytes before it */
#define MP3NAV_FRAME_BAD       (-2)  /* damaged, unsupported or reservoir-starved frame dropped (Layers I-III) */
#define MP3NAV_FRAME_SMALLBUF  (-3)  /* decoded, but capacity too small; dropped */
#define MP3NAV_FRAME_ARG       (-4)  /* bad argument */
#ifndef MP3NAV_DEEMPH_AUTO
#define MP3NAV_DEEMPH_AUTO     0     /* follow frame header emphasis bits (default) */
#define MP3NAV_DEEMPH_OFF      1     /* ignore frame header emphasis bits */
#define MP3NAV_DEEMPH_5015     2     /* force 50/15 us de-emphasis */
#define MP3NAV_DEEMPH_J17      3     /* force CCITT J.17 de-emphasis */
#endif
size_t mp3nav_frame_memsize(void);
mp3nav_frame_dec *mp3nav_frame_init(void *mem, size_t memsize);   /* 0 if mem null, not 8-aligned or too small */
void mp3nav_frame_reset(mp3nav_frame_dec *d);                     /* drop reservoir and filter state */
/* CRC check status of the last frame decoded: 1 = OK, 0 = mismatch, -1 = unprotected, reset, or null. */
int mp3nav_frame_last_crc(const mp3nav_frame_dec *d);
/* Set de-emphasis filter mode (MP3NAV_DEEMPH_*). Returns 0 on success or MP3NAV_FRAME_ARG. */
int mp3nav_frame_set_deemphasis(mp3nav_frame_dec *d, int mode);
int mp3nav_frame_decode(mp3nav_frame_dec *d, const unsigned char *in, size_t avail, size_t *used,
                        short *pcm, size_t capacity, mp3nav_frame_info *info);
/* mp3nav_frame_decode, run by ros on the given stack (see mp3nav_onstack.h); ARG for a null ros. */
int mp3nav_frame_decode_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                                mp3nav_frame_dec *d, const unsigned char *in, size_t avail,
                                size_t *used, short *pcm, size_t capacity,
                                mp3nav_frame_info *info);

#ifdef __cplusplus
}
#endif
#endif
