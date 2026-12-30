/* MP3Nav stream API (spec/SPEC.md section 6.1).
 * Run-on-stack variants are declared in mp3nav_onstack.h.
 * License: MIT OR Apache-2.0. */
#ifndef MP3NAV_H
#define MP3NAV_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

#define MP3NAV_MAX_FRAME      1152   /* most samples per channel in one frame */
#define MP3NAV_MIN_WINDOW     4096   /* input window bytes */
#define MP3NAV_DEFAULT_WINDOW 8192
typedef enum { MP3NAV_OK = 0, MP3NAV_ERR_FORMAT = -1, MP3NAV_ERR_UNSUP = -2,
               MP3NAV_ERR_DECODE = -3, MP3NAV_ERR_ARG = -4 } mp3nav_result;
typedef struct {
   size_t (*read)(void *ptr, size_t size, size_t nmemb, void *datasource);
   int    (*seek)(void *datasource, long long offset, int whence); /* SEEK_SET 0, SEEK_END 2; 0 = ok */
   int    (*close)(void *datasource);                             /* never called */
   long   (*tell)(void *datasource);                              /* -1 = failure */
} mp3nav_callbacks;
typedef struct mp3nav_stream mp3nav_stream;

#ifndef MP3NAV_DEEMPH_AUTO
#define MP3NAV_DEEMPH_AUTO     0     /* follow frame header emphasis bits (default) */
#define MP3NAV_DEEMPH_OFF      1     /* ignore frame header emphasis bits */
#define MP3NAV_DEEMPH_5015     2     /* force 50/15 us de-emphasis */
#define MP3NAV_DEEMPH_J17      3     /* force CCITT J.17 de-emphasis */
#endif

/* One checkpoint in a caller-allocated VBR seek index (mp3nav_build_index / mp3nav_seek_indexed). */
typedef struct {
   unsigned long long offset;        /* byte offset of the frame header in the source */
   unsigned long long frame;         /* zero-based audio frame index */
} mp3nav_seek_entry;

/* Memory for a stream with a window-byte input window: the fixed part + max(window, MIN_WINDOW),
 * rounded up to 8. Saturates at SIZE_MAX for a window too big to allocate. */
size_t mp3nav_memsize(size_t window);
/* mem: 8-aligned, memsize >= mp3nav_memsize(MP3NAV_MIN_WINDOW). *out is written only on OK. */
mp3nav_result mp3nav_open(mp3nav_stream **out, void *mem, size_t memsize,
                          void *datasource, const mp3nav_callbacks *cb);
mp3nav_result mp3nav_open_memory(mp3nav_stream **out, void *mem, size_t memsize,
                                 const void *data, size_t len);
/* capacity counts samples per channel: pcm holds capacity x channels interleaved shorts. Returns
 * samples per channel (> 0), 0 at the end, or a negative mp3nav_result. */
int  mp3nav_read(mp3nav_stream *s, short *pcm, int capacity);
int  mp3nav_channels(const mp3nav_stream *s);
long mp3nav_rate(const mp3nav_stream *s);
long long mp3nav_duration(const mp3nav_stream *s);   /* -1 when unknown */
int  mp3nav_duration_exact(const mp3nav_stream *s);
int  mp3nav_seek(mp3nav_stream *s, long long sample);
long long mp3nav_tell(const mp3nav_stream *s);
unsigned long mp3nav_skipped_frames(const mp3nav_stream *s);
/* Enable (non-zero) or disable (0, default) optional packet-loss concealment on dropped frames. */
int  mp3nav_set_plc(mp3nav_stream *s, int enable);
/* Set de-emphasis filter mode (MP3NAV_DEEMPH_*). Returns MP3NAV_OK or MP3NAV_ERR_ARG. */
int  mp3nav_set_deemphasis(mp3nav_stream *s, int mode);
/* Scan frame headers into caller-provided entries[0..max_entries] (zero allocation), upgrade
 * duration to exact, restore stream position, and return entries written (>= 0) or negative error. */
int  mp3nav_build_index(mp3nav_stream *s, mp3nav_seek_entry *entries, size_t max_entries);
/* Sample-exact seek using an index from mp3nav_build_index (falls back to mp3nav_seek if count == 0). */
int  mp3nav_seek_indexed(mp3nav_stream *s, const mp3nav_seek_entry *entries, size_t count,
                         long long sample);
void mp3nav_close(mp3nav_stream *s);

#ifdef __cplusplus
}
#endif
#endif
