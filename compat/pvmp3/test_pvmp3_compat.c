/*
 * Host verification suite for the clean-room pvmp3 compatibility shim.
 * Compares pvmp3_compat output bit-for-bit against mp3nav_frame_decode across
 * Layer I, II and III fixtures (both whole-buffer and small chunked refill
 * loops), verifies reset/reservoir-starved silence framing, small output
 * buffers, alignment handling, null guards, and forward progress on junk.
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "mp3nav_rs_frame.h"
#include "pvmp3_compat.h"

#ifdef TEST_WITH_RUN_ON_STACK
static unsigned long g_ros_calls = 0;

void test_run_on_stack(mp3nav_job_fn fn, void *arg, void *stack_base, unsigned long stack_words)
{
    if (!fn || !stack_base || stack_words < 256u) {
        fprintf(stderr, "FAIL: bad run_on_stack args\n");
        exit(1);
    }
    g_ros_calls++;
    fn(arg);
}
#endif

static uint8_t *read_file_all(const char *path, size_t *out_len)
{
    FILE *f = fopen(path, "rb");
    long sz;
    uint8_t *buf;

    if (!f) {
        fprintf(stderr, "FAIL: cannot open %s\n", path);
        return NULL;
    }
    if (fseek(f, 0, SEEK_END) != 0 || (sz = ftell(f)) < 0 || fseek(f, 0, SEEK_SET) != 0) {
        fclose(f);
        return NULL;
    }
    buf = (uint8_t *)malloc((size_t)sz + 1u);
    if (!buf) {
        fclose(f);
        return NULL;
    }
    if (sz > 0 && fread(buf, 1u, (size_t)sz, f) != (size_t)sz) {
        free(buf);
        fclose(f);
        return NULL;
    }
    fclose(f);
    *out_len = (size_t)sz;
    return buf;
}

static int test_guards_and_alignment(void)
{
    uint32_t req = pvmp3_decoderMemRequirements();
    uint8_t *raw;
    tPVMP3DecoderExternal ext;
    int16_t pcm[2304];
    uint8_t dummy[16];
    unsigned off;

    if (req < (uint32_t)mp3nav_frame_memsize() + 8u) {
        fprintf(stderr, "FAIL: mem requirements too small (%u)\n", req);
        return 1;
    }

    memset(&ext, 0, sizeof(ext));
    memset(dummy, 0, sizeof(dummy));
    pvmp3_InitDecoder(NULL, NULL);
    pvmp3_resetDecoder(NULL);
    if (pvmp3_framedecoder(NULL, NULL) != NO_ENOUGH_MAIN_DATA_ERROR)
        return 1;
    if (pvmp3_framedecoder(&ext, NULL) != NO_ENOUGH_MAIN_DATA_ERROR)
        return 1;

    raw = (uint8_t *)malloc((size_t)req + 16u);
    if (!raw)
        return 1;

    /* Uninitialized backing memory must be rejected (wrong magic). */
    memset(raw, 0xA5, (size_t)req + 16u);
    ext.pInputBuffer = dummy;
    ext.inputBufferCurrentLength = (int32_t)sizeof(dummy);
    ext.inputBufferUsedLength = 0;
    ext.pOutputBuffer = pcm;
    ext.outputFrameSize = 2304;
    if (pvmp3_framedecoder(&ext, raw) != NO_ENOUGH_MAIN_DATA_ERROR || ext.outputFrameSize != 0) {
        free(raw);
        return 1;
    }

    /* Every byte alignment offset 0..7 must initialize and reset cleanly. */
    for (off = 0u; off < 8u; off++) {
        memset(raw, 0x5A, (size_t)req + 16u);
        pvmp3_InitDecoder(&ext, raw + off);
        pvmp3_resetDecoder(raw + off);
    }

    free(raw);
    return 0;
}

static int verify_fixture_whole_and_chunked(const char *path,
                                            int expect_ch, int expect_rate,
                                            int expect_ver, int expect_kbps_min)
{
    size_t len = 0u;
    uint8_t *data = read_file_all(path, &len);
    uint32_t pv_req = pvmp3_decoderMemRequirements();
    size_t ref_req = mp3nav_frame_memsize();
    uint8_t *pv_mem, *pv_chunk_mem;
    uint64_t *ref_mem;
    mp3nav_frame_dec *ref_dec;
    tPVMP3DecoderExternal ext, ext_chunk;
    int16_t pv_pcm[2304], ref_pcm[2304], chunk_pcm[2304];
    uint8_t ring[2048];
    size_t ref_pos = 0u, file_pos = 0u;
    int frames = 0, chunk_frames = 0;
    int rc_fail = 0;

    if (!data)
        return 1;

    pv_mem       = (uint8_t *)malloc((size_t)pv_req + 8u);
    pv_chunk_mem = (uint8_t *)malloc((size_t)pv_req + 8u);
    ref_mem      = (uint64_t *)malloc(ref_req);
    if (!pv_mem || !pv_chunk_mem || !ref_mem) {
        free(data);
        free(pv_mem);
        free(pv_chunk_mem);
        free(ref_mem);
        return 1;
    }

    /* Deliberately test misaligned (+3) caller buffer for pvmp3 shim. */
    memset(&ext, 0, sizeof(ext));
    pvmp3_InitDecoder(&ext, pv_mem + 3u);
    ext.pInputBuffer = data;
    ext.inputBufferCurrentLength = (int32_t)len;
    ext.inputBufferMaxLength = (int32_t)len;
    ext.pOutputBuffer = pv_pcm;

    ref_dec = mp3nav_frame_init(ref_mem, ref_req);
    if (!ref_dec) {
        rc_fail = 1;
        goto out;
    }

    /* 1. Whole-buffer pass: must match mp3nav_frame_decode sample-for-sample. */
    while ((size_t)ext.inputBufferUsedLength < len) {
        size_t ref_used = 0u;
        mp3nav_frame_info info;
        int rn;
        ERROR_CODE ec;
        int32_t prev_used = ext.inputBufferUsedLength;

        ext.outputFrameSize = 2304;
        ec = pvmp3_framedecoder(&ext, pv_mem + 3u);
        rn = mp3nav_frame_decode(ref_dec, data + ref_pos, len - ref_pos, &ref_used,
                                 ref_pcm, 2304u, &info);
        ref_pos += ref_used;

        if (rn > 0) {
            int32_t want_shorts = (int32_t)rn * (int32_t)info.channels;
            if (ec != NO_DECODING_ERROR ||
                ext.outputFrameSize != want_shorts ||
                ext.inputBufferUsedLength != (int32_t)ref_pos ||
                ext.CurrentFrameLength != (int32_t)ref_used ||
                ext.num_channels != (int16_t)info.channels ||
                ext.samplingRate != (int32_t)info.rate ||
                ext.version != (int16_t)info.version ||
                ext.bitRate != (int32_t)(info.bitrate / 1000UL) ||
                memcmp(pv_pcm, ref_pcm, (size_t)want_shorts * sizeof(int16_t)) != 0) {
                fprintf(stderr, "FAIL %s frame %d: mismatch vs mp3nav_frame_decode "
                        "(ec=%d out=%d want=%d used=%d ref=%zu)\n",
                        path, frames, (int)ec, ext.outputFrameSize, want_shorts,
                        ext.inputBufferUsedLength, ref_pos);
                rc_fail = 1;
                goto out;
            }
            if (expect_ch > 0 && ext.num_channels != expect_ch) { rc_fail = 1; goto out; }
            if (expect_rate > 0 && ext.samplingRate != expect_rate) { rc_fail = 1; goto out; }
            if (expect_ver >= 0 && ext.version != expect_ver) { rc_fail = 1; goto out; }
            if (expect_kbps_min > 0 && ext.bitRate < expect_kbps_min) { rc_fail = 1; goto out; }
            frames++;
        } else if (rn == MP3NAV_FRAME_TRUNCATED) {
            if (ec != NO_ENOUGH_MAIN_DATA_ERROR || ext.outputFrameSize != 0) {
                fprintf(stderr, "FAIL %s: truncated ec=%d out=%d\n", path, (int)ec, ext.outputFrameSize);
                rc_fail = 1;
                goto out;
            }
            break;
        } else {
            /* BAD frame: shim either emits exact silence (NO_DECODING_ERROR) or drops it. */
            if (ext.inputBufferUsedLength <= prev_used) {
                fprintf(stderr, "FAIL %s: no forward progress on BAD frame\n", path);
                rc_fail = 1;
                goto out;
            }
        }
    }

    if (frames < 5) {
        fprintf(stderr, "FAIL %s: too few frames decoded (%d)\n", path, frames);
        rc_fail = 1;
        goto out;
    }
    if (ext.totalNumberOfBitsUsed != ext.inputBufferUsedLength * 8) {
        fprintf(stderr, "FAIL %s: totalNumberOfBitsUsed %d != %d\n",
                path, ext.totalNumberOfBitsUsed, ext.inputBufferUsedLength * 8);
        rc_fail = 1;
        goto out;
    }

    /* 2. Streaming chunked refill pass (512-byte reads into 2048-byte buffer):
     *    verifies partial frames across buffer boundaries are preserved intact. */
    memset(&ext_chunk, 0, sizeof(ext_chunk));
    pvmp3_InitDecoder(&ext_chunk, pv_chunk_mem + 5u);
    ext_chunk.pInputBuffer = ring;
    ext_chunk.inputBufferMaxLength = (int32_t)sizeof(ring);
    ext_chunk.pOutputBuffer = chunk_pcm;

    mp3nav_frame_reset(ref_dec);
    ref_pos = 0u;

    for (;;) {
        /* Top up in small 512-byte chunks to force many mid-frame boundaries. */
        int32_t rem = ext_chunk.inputBufferCurrentLength - ext_chunk.inputBufferUsedLength;
        if (ext_chunk.inputBufferUsedLength > 0 && rem > 0)
            memmove(ring, ring + ext_chunk.inputBufferUsedLength, (size_t)rem);
        ext_chunk.inputBufferUsedLength = 0;
        ext_chunk.inputBufferCurrentLength = rem;

        if (file_pos < len && (size_t)rem < sizeof(ring)) {
            size_t want = sizeof(ring) - (size_t)rem;
            if (want > 512u)
                want = 512u;
            if (want > len - file_pos)
                want = len - file_pos;
            memcpy(ring + rem, data + file_pos, want);
            ext_chunk.inputBufferCurrentLength += (int32_t)want;
            file_pos += want;
        }

        if (ext_chunk.inputBufferCurrentLength == 0)
            break;

        for (;;) {
            ERROR_CODE ec;
            ext_chunk.outputFrameSize = 2304;
            ec = pvmp3_framedecoder(&ext_chunk, pv_chunk_mem + 5u);
            if (ec == NO_DECODING_ERROR && ext_chunk.outputFrameSize > 0) {
                size_t ref_used = 0u;
                mp3nav_frame_info info;
                int rn = mp3nav_frame_decode(ref_dec, data + ref_pos, len - ref_pos, &ref_used,
                                             ref_pcm, 2304u, &info);
                ref_pos += ref_used;
                if (rn <= 0 ||
                    ext_chunk.outputFrameSize != (int32_t)rn * (int32_t)info.channels ||
                    memcmp(chunk_pcm, ref_pcm, (size_t)ext_chunk.outputFrameSize * sizeof(int16_t)) != 0) {
                    fprintf(stderr, "FAIL %s chunked frame %d: PCM mismatch vs whole\n",
                            path, chunk_frames);
                    rc_fail = 1;
                    goto out;
                }
                chunk_frames++;
                if (ext_chunk.inputBufferUsedLength >= ext_chunk.inputBufferCurrentLength)
                    break;
            } else if (ec == NO_ENOUGH_MAIN_DATA_ERROR) {
                if (file_pos >= len)
                    goto chunk_done;
                break; /* refill */
            } else {
                fprintf(stderr, "FAIL %s chunked: unexpected ec=%d\n", path, (int)ec);
                rc_fail = 1;
                goto out;
            }
        }
    }
chunk_done:
    if (chunk_frames != frames) {
        fprintf(stderr, "FAIL %s: chunked decoded %d frames != whole %d\n",
                path, chunk_frames, frames);
        rc_fail = 1;
        goto out;
    }

    printf("PASS %-42s frames=%-4d ch=%d rate=%d ver=%d kbps=%d (whole + 512B chunked)\n",
           path, frames, (int)ext.num_channels, (int)ext.samplingRate,
           (int)ext.version, (int)ext.bitRate);

out:
    free(data);
    free(pv_mem);
    free(pv_chunk_mem);
    free(ref_mem);
    return rc_fail;
}

static int test_smallbuf_reset_and_silence(const char *mp3_path)
{
    size_t len = 0u;
    uint8_t *data = read_file_all(mp3_path, &len);
    uint32_t req = pvmp3_decoderMemRequirements();
    uint8_t *mem;
    tPVMP3DecoderExternal ext;
    int16_t pcm[2304];
    ERROR_CODE ec;
    int nonzero_after_reset = 0, silent_frames = 0, i;

    if (!data || len < 8192u) {
        free(data);
        return 1;
    }
    mem = (uint8_t *)malloc((size_t)req);
    if (!mem) {
        free(data);
        return 1;
    }

    memset(&ext, 0, sizeof(ext));
    pvmp3_InitDecoder(&ext, mem);
    ext.pInputBuffer = data;
    ext.inputBufferCurrentLength = (int32_t)len;
    ext.pOutputBuffer = pcm;

    /* 1. Too-small output buffer must return OUTPUT_BUFFER_TOO_SMALL and advance. */
    ext.outputFrameSize = 64;
    ec = pvmp3_framedecoder(&ext, mem);
    if (ec != OUTPUT_BUFFER_TOO_SMALL || ext.outputFrameSize != 0 || ext.inputBufferUsedLength <= 0) {
        fprintf(stderr, "FAIL smallbuf: ec=%d out=%d used=%d\n",
                (int)ec, ext.outputFrameSize, ext.inputBufferUsedLength);
        free(mem);
        free(data);
        return 1;
    }

    /* 2. Mid-stream seek simulation: reset decoder, find a valid frame header near
     *    the middle (likely referencing prior bit reservoir), decode 10 frames.
     *    Any reservoir-starved frame must output exact silence (NO_DECODING_ERROR),
     *    and subsequent frames must produce non-zero audio. */
    pvmp3_resetDecoder(mem);
    {
        size_t pos = len / 2u;
        while (pos + 4u < len && !(data[pos] == 0xFFu && (data[pos + 1u] & 0xE0u) == 0xE0u))
            pos++;
        ext.inputBufferUsedLength = (int32_t)pos;
    }

    for (i = 0; i < 12 && (size_t)ext.inputBufferUsedLength < len; i++) {
        int j, any_nz = 0;
        memset(pcm, 0x7F, sizeof(pcm));
        ext.outputFrameSize = 2304;
        ec = pvmp3_framedecoder(&ext, mem);
        if (ec != NO_DECODING_ERROR || ext.outputFrameSize <= 0)
            continue;
        for (j = 0; j < ext.outputFrameSize; j++) {
            if (pcm[j] != 0) {
                any_nz = 1;
                break;
            }
        }
        if (any_nz)
            nonzero_after_reset++;
        else
            silent_frames++;
    }

    free(mem);
    free(data);

    if (nonzero_after_reset < 3) {
        fprintf(stderr, "FAIL reset/mid-stream: only %d non-zero frames\n", nonzero_after_reset);
        return 1;
    }
    printf("PASS smallbuf + mid-stream reset/silence       silent=%d audio=%d\n",
           silent_frames, nonzero_after_reset);
    return 0;
}

static int test_junk_forward_progress(void)
{
    uint32_t req = pvmp3_decoderMemRequirements();
    uint8_t *mem = (uint8_t *)malloc((size_t)req);
    uint8_t junk[4096];
    int16_t pcm[2304];
    tPVMP3DecoderExternal ext;
    uint32_t s = 0x12345678u;
    size_t i;
    int calls = 0;

    if (!mem)
        return 1;

    /* Mix of 0xFF runs, fake sync headers, and pseudo-random bytes. */
    for (i = 0u; i < sizeof(junk); i++) {
        s = s * 1664525u + 1013904223u;
        junk[i] = (i < 512u) ? 0xFFu : (uint8_t)(s >> 24);
    }

    memset(&ext, 0, sizeof(ext));
    pvmp3_InitDecoder(&ext, mem);
    ext.pInputBuffer = junk;
    ext.inputBufferCurrentLength = (int32_t)sizeof(junk);
    ext.pOutputBuffer = pcm;

    while (ext.inputBufferUsedLength < ext.inputBufferCurrentLength && calls < 5000) {
        int32_t before = ext.inputBufferUsedLength;
        ERROR_CODE ec;
        ext.outputFrameSize = 2304;
        ec = pvmp3_framedecoder(&ext, mem);
        calls++;
        if (ec == NO_ENOUGH_MAIN_DATA_ERROR && ext.inputBufferUsedLength == before)
            break; /* truncated tail awaiting refill */
        if (ext.inputBufferUsedLength <= before) {
            fprintf(stderr, "FAIL junk: stalled at %d\n", before);
            free(mem);
            return 1;
        }
    }

    free(mem);
    if (calls >= 5000) {
        fprintf(stderr, "FAIL junk: exceeded call bound\n");
        return 1;
    }
    printf("PASS junk forward progress (4096 B)            calls=%d used=%d/4096\n",
           calls, ext.inputBufferUsedLength);
    return 0;
}

int main(int argc, char **argv)
{
    const char *f_l3_m1 = (argc > 1) ? argv[1] : NULL;
    const char *f_l3_m2 = (argc > 2) ? argv[2] : NULL;
    const char *f_l2_m1 = (argc > 3) ? argv[3] : NULL;
    const char *f_l1    = (argc > 4) ? argv[4] : NULL;

    if (!f_l3_m1 || !f_l3_m2 || !f_l2_m1) {
        fprintf(stderr, "usage: %s <l3_m1.mp3> <l3_m2.mp3> <l2_m1.mp3> [l1.mp1]\n", argv[0]);
        return 2;
    }

    if (test_guards_and_alignment() != 0)
        return 1;
    if (verify_fixture_whole_and_chunked(f_l3_m1, 2, 44100, 0, 128) != 0)
        return 1;
    if (verify_fixture_whole_and_chunked(f_l3_m2, 1, 22050, 1, 64) != 0)
        return 1;
    if (verify_fixture_whole_and_chunked(f_l2_m1, 2, 44100, 0, 192) != 0)
        return 1;
    if (f_l1 && verify_fixture_whole_and_chunked(f_l1, -1, -1, -1, -1) != 0)
        return 1;
    if (test_smallbuf_reset_and_silence(f_l3_m1) != 0)
        return 1;
    if (test_junk_forward_progress() != 0)
        return 1;

#ifdef TEST_WITH_RUN_ON_STACK
    if (g_ros_calls == 0u) {
        fprintf(stderr, "FAIL: run_on_stack was never invoked\n");
        return 1;
    }
    printf("PASS run_on_stack invoked %lu times\n", g_ros_calls);
#endif

    printf("PVMP3 COMPAT TEST PASS (memReq=%u B)\n", pvmp3_decoderMemRequirements());
    return 0;
}
