/* MP3Nav-RS stream API (spec/SPEC.md section 6.1), with the names, types and values of MP3Nav's
 * mp3nav.h. The run-on-stack variants are in mp3nav_rs_onstack.h. */
#ifndef MP3NAV_RS_H
#define MP3NAV_RS_H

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
void mp3nav_close(mp3nav_stream *s);

#ifdef __cplusplus
}
#endif
#endif
