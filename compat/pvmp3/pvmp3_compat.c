/*
 * Clean-room PacketVideo OpenCORE pvmp3 drop-in compatibility layer over
 * MP3Nav-RS (crates/mp3nav-ffi/include/mp3nav_rs_frame.h).
 *
 * License: MIT OR Apache-2.0.
 * Zero heap allocation, zero mutable static state, zero floating point.
 */
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "mp3nav_rs_frame.h"
#include "pvmp3_compat.h"

#ifndef MP3NAV_PVMP3_DROP_TRUNCATED
#define MP3NAV_PVMP3_DROP_TRUNCATED 0
#endif

#ifndef MP3NAV_PVMP3_SILENCE_ON_BAD
#define MP3NAV_PVMP3_SILENCE_ON_BAD 1
#endif

#ifdef MP3NAV_PVMP3_RUN_ON_STACK_EXTERN
extern void MP3NAV_PVMP3_RUN_ON_STACK_EXTERN(mp3nav_job_fn fn, void *arg,
                                             void *stack_base, unsigned long stack_words);
#ifndef MP3NAV_PVMP3_RUN_ON_STACK
#define MP3NAV_PVMP3_RUN_ON_STACK MP3NAV_PVMP3_RUN_ON_STACK_EXTERN
#endif
#endif

#ifdef MP3NAV_PVMP3_RUN_ON_STACK
#ifndef MP3NAV_PVMP3_STACK_WORDS
#define MP3NAV_PVMP3_STACK_WORDS MP3NAV_ONSTACK_WORDS
#endif
/* Round up to an even word count so the trailing mp3nav_frame state stays 8-byte aligned. */
#define PVMP3_STACK_WORDS_ALIGNED (((MP3NAV_PVMP3_STACK_WORDS) + 1u) & ~1u)
#endif

#define PVMP3_CTX_MAGIC 0x3350334Du /* "M3P3" */

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#if UINTPTR_MAX == 0xFFFFFFFFu
_Static_assert(offsetof(tPVMP3DecoderExternal, num_channels) == 0x18u, "num_channels offset");
_Static_assert(offsetof(tPVMP3DecoderExternal, outputFrameSize) == 0x24u, "outputFrameSize offset");
_Static_assert(offsetof(tPVMP3DecoderExternal, pOutputBuffer) == 0x30u, "pOutputBuffer offset");
_Static_assert(sizeof(tPVMP3DecoderExternal) == 0x34u, "32-bit tPVMP3DecoderExternal size");
#endif
#endif

typedef struct pvmp3_ctx {
    mp3nav_frame_dec *dec;
    uint32_t          magic;
#if UINTPTR_MAX > 0xFFFFFFFFu
    uint32_t          pad_align;
#endif
#ifdef MP3NAV_PVMP3_RUN_ON_STACK
    uint32_t          stack[PVMP3_STACK_WORDS_ALIGNED];
#endif
    uint64_t          mem[1]; /* 8-byte aligned backing store for mp3nav_frame_dec */
} pvmp3_ctx;

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert((offsetof(pvmp3_ctx, mem) & 7u) == 0u, "mp3nav_frame state must be 8-byte aligned");
#endif

static pvmp3_ctx *ctx_of(void *raw)
{
    uintptr_t p;

    if (!raw)
        return NULL;
    p = ((uintptr_t)raw + (uintptr_t)7u) & ~(uintptr_t)7u;
    return (pvmp3_ctx *)p;
}

#if MP3NAV_PVMP3_SILENCE_ON_BAD
/*
 * ISO/IEC 11172-3 / 13818-3 / MPEG-2.5 frame header parser (SPEC 4.1).
 * Used only when mp3nav_frame_decode returns MP3NAV_FRAME_BAD to determine
 * whether the consumed bytes matched a valid frame header so one silent frame
 * of exact length can be emitted to preserve host audio timing.
 * Returns frame length in bytes for a valid non-free-format header, else 0.
 */
static uint32_t hdr_parse(const uint8_t *p, size_t n,
                          uint32_t *spf, uint32_t *ch,
                          uint32_t *rate, uint32_t *kbps, uint32_t *ver)
{
    static const uint16_t br[2][3][15] = {
        {
            {0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448},
            {0, 32, 48, 56,  64,  80,  96, 112, 128, 160, 192, 224, 256, 320, 384},
            {0, 32, 40, 48,  56,  64,  80,  96, 112, 128, 160, 192, 224, 256, 320}
        },
        {
            {0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256},
            {0,  8, 16, 24, 32, 40, 48,  56,  64,  80,  96, 112, 128, 144, 160},
            {0,  8, 16, 24, 32, 40, 48,  56,  64,  80,  96, 112, 128, 144, 160}
        }
    };
    static const uint16_t sr[3] = {44100u, 48000u, 32000u};
    uint32_t v, lay, bri, sri, pad, lsf;

    if (n < 4u || p[0] != 0xFFu || (p[1] & 0xE0u) != 0xE0u)
        return 0u;
    v   = (uint32_t)((p[1] >> 3) & 3u); /* 3=MPEG-1, 2=MPEG-2, 0=MPEG-2.5 */
    lay = 4u - (uint32_t)((p[1] >> 1) & 3u);
    bri = (uint32_t)(p[2] >> 4);
    sri = (uint32_t)((p[2] >> 2) & 3u);
    pad = (uint32_t)((p[2] >> 1) & 1u);
    if (v == 1u || lay == 4u || bri == 0u || bri == 15u || sri == 3u)
        return 0u;

    lsf   = (v != 3u) ? 1u : 0u;
    *ver  = (v == 3u) ? 0u : ((v == 2u) ? 1u : 2u);
    *kbps = (uint32_t)br[lsf][lay - 1u][bri];
    *rate = (uint32_t)sr[sri] >> (v == 3u ? 0u : (v == 2u ? 1u : 2u));
    *ch   = ((p[3] >> 6) == 3u) ? 1u : 2u;
    *spf  = (lay == 1u) ? 384u : ((lay == 3u && lsf) ? 576u : 1152u);

    if (lay == 1u)
        return ((12u * (*kbps) * 1000u) / (*rate) + pad) * 4u;
    return (((lay == 3u && lsf) ? 72u : 144u) * (*kbps) * 1000u) / (*rate) + pad;
}
#endif

uint32_t pvmp3_decoderMemRequirements(void)
{
    return (uint32_t)(offsetof(pvmp3_ctx, mem) + mp3nav_frame_memsize() + 8u);
}

void pvmp3_InitDecoder(tPVMP3DecoderExternal *pExt, void *pMem)
{
    pvmp3_ctx *c = ctx_of(pMem);

    if (pExt) {
        pExt->totalNumberOfBitsUsed    = 0;
        pExt->inputBufferCurrentLength = 0;
        pExt->inputBufferUsedLength    = 0;
        pExt->CurrentFrameLength       = 0;
        pExt->outputFrameSize          = 0;
    }
    if (!c)
        return;
    c->magic = PVMP3_CTX_MAGIC;
    c->dec   = mp3nav_frame_init(c->mem, mp3nav_frame_memsize());
}

void pvmp3_resetDecoder(void *pMem)
{
    pvmp3_ctx *c = ctx_of(pMem);

    if (c && c->magic == PVMP3_CTX_MAGIC && c->dec)
        mp3nav_frame_reset(c->dec);
}

ERROR_CODE pvmp3_framedecoder(tPVMP3DecoderExternal *pExt, void *pMem)
{
    pvmp3_ctx *c = ctx_of(pMem);
    int32_t cap_in;
    size_t cap, avail, used = 0u;
    mp3nav_frame_info info;
    const uint8_t *p;
    ERROR_CODE rc = NO_DECODING_ERROR;
    int n;

    if (!pExt)
        return NO_ENOUGH_MAIN_DATA_ERROR;

    cap_in = pExt->outputFrameSize;
    pExt->outputFrameSize    = 0;
    pExt->CurrentFrameLength = 0;

    if (!c || c->magic != PVMP3_CTX_MAGIC || !c->dec ||
        !pExt->pInputBuffer || !pExt->pOutputBuffer ||
        pExt->inputBufferCurrentLength <= 0 ||
        pExt->inputBufferUsedLength < 0 ||
        pExt->inputBufferUsedLength >= pExt->inputBufferCurrentLength) {
        return NO_ENOUGH_MAIN_DATA_ERROR;
    }

    cap   = (cap_in > 0) ? (size_t)cap_in : 0u;
    p     = pExt->pInputBuffer + (size_t)pExt->inputBufferUsedLength;
    avail = (size_t)(pExt->inputBufferCurrentLength - pExt->inputBufferUsedLength);

#ifdef MP3NAV_PVMP3_RUN_ON_STACK
    n = mp3nav_frame_decode_onstack((mp3nav_run_on_stack_fn)(MP3NAV_PVMP3_RUN_ON_STACK),
                                    c->stack, (unsigned long)PVMP3_STACK_WORDS_ALIGNED,
                                    c->dec, p, avail, &used,
                                    (short *)pExt->pOutputBuffer, cap, &info);
#else
    n = mp3nav_frame_decode(c->dec, p, avail, &used,
                            (short *)pExt->pOutputBuffer, cap, &info);
#endif

    if (n > 0) {
        pExt->outputFrameSize    = (int32_t)n * (int32_t)info.channels;
        pExt->num_channels       = (int16_t)info.channels;
        pExt->version            = (int16_t)info.version;
        pExt->samplingRate       = (int32_t)info.rate;
        pExt->bitRate            = (int32_t)(info.bitrate / 1000UL);
        pExt->CurrentFrameLength = (int32_t)used;
    } else if (n == MP3NAV_FRAME_TRUNCATED) {
#if MP3NAV_PVMP3_DROP_TRUNCATED
        used = avail;
#endif
        rc = NO_ENOUGH_MAIN_DATA_ERROR;
    } else if (n == MP3NAV_FRAME_SMALLBUF) {
        rc = OUTPUT_BUFFER_TOO_SMALL;
    } else {
#if MP3NAV_PVMP3_SILENCE_ON_BAD
        uint32_t flen, spf, ch, rate, kbps, ver;

        if (n == MP3NAV_FRAME_BAD &&
            (flen = hdr_parse(p, avail, &spf, &ch, &rate, &kbps, &ver)) != 0u &&
            used == (size_t)flen) {
            size_t total_samples = (size_t)spf * (size_t)ch;
            if (total_samples <= cap) {
                memset(pExt->pOutputBuffer, 0, total_samples * sizeof(int16_t));
                pExt->outputFrameSize    = (int32_t)total_samples;
                pExt->num_channels       = (int16_t)ch;
                pExt->version            = (int16_t)ver;
                pExt->samplingRate       = (int32_t)rate;
                pExt->bitRate            = (int32_t)kbps;
                pExt->CurrentFrameLength = (int32_t)flen;
                rc = NO_DECODING_ERROR;
            } else {
                rc = OUTPUT_BUFFER_TOO_SMALL;
            }
        } else {
            rc = NO_ENOUGH_MAIN_DATA_ERROR;
        }
#else
        rc = NO_ENOUGH_MAIN_DATA_ERROR;
#endif
    }

    /* Guarantee forward progress on every non-truncated call. */
    if (n != MP3NAV_FRAME_TRUNCATED && used == 0u && avail > 0u)
        used = 1u;
    if (used > avail)
        used = avail;

    pExt->inputBufferUsedLength += (int32_t)used;
    pExt->totalNumberOfBitsUsed += (int32_t)((uint32_t)used << 3);
    return rc;
}
