/* Shared bare-metal benchmark harness for MP3 decoders on ARM1176 (Unicorn). */
#ifndef BENCH_H
#define BENCH_H

#ifdef __cplusplus
extern "C" {
#endif

/* Filled by run_bench.py before start (in) and by bench_main (out). Fixed address BENCH_CTX. */
struct bench_ctx {
   const unsigned char *in;
   unsigned long in_len;
   short *out;
   unsigned long out_cap;        /* shorts */
   long rc;                      /* 0, or the first negative adapter result */
   unsigned long frames;         /* calls that produced PCM */
   unsigned long empty;          /* calls that consumed input but produced no PCM */
   unsigned long samples;        /* shorts written, all channels */
   long channels;
   long rate;
   unsigned long heap_peak;      /* bytes handed out by malloc/calloc/realloc */
   unsigned long sp_main;        /* SP inside bench_main, before the first decoder call */
};

#define BENCH_CTX 0x00F00000UL

/* Stream harness (adapt_stream_api.c), at STREAM_CTX in the same page: written by run_bench.py
 * before start (in) and by stream_main (out). */
#define STREAM_MAX_SEEKS 8
#define STREAM_READS_AFTER_SEEK 4
#define STREAM_PRIV_WORDS 4096          /* the private stack of --onstack runs: 16 KB */
struct stream_ctx {
   unsigned long flags;                 /* in: STREAM_FULL (read to the end), STREAM_ONSTACK */
   unsigned long n_seeks;               /* in: seek targets (samples), each followed by 4 reads */
   unsigned long seeks[STREAM_MAX_SEEKS];
   long open_rc;                        /* out: mp3nav_open's result */
   long end_rc;                         /* out: the result that ended the full read (0 = end) */
   long channels;
   long rate;
   unsigned long dur_lo, dur_hi;        /* out: mp3nav_duration (two's complement, 64 bit) */
   unsigned long exact;
   unsigned long memsize;               /* out: mp3nav_memsize(MP3NAV_DEFAULT_WINDOW) */
   unsigned long tells[STREAM_MAX_SEEKS]; /* out: mp3nav_tell right after each seek */
   unsigned long window;                  /* in: input window bytes (0 = MP3NAV_DEFAULT_WINDOW); plan 4 task 5 */
};
#define STREAM_CTX (BENCH_CTX + 0x100UL)
#define STREAM_FULL 1UL
#define STREAM_ONSTACK 2UL
#define STREAM_FORWARD 8UL                /* in: forward-only source (no length, no seeks) */
#define STREAM_LINK 4UL                 /* never set: makes the link keep the frame API calls below */
/* stream_mark(seq, kind, result, skipped): no-op the runner hooks after each stream call. */
enum { MARK_BEGIN = 0, MARK_OPEN = 1, MARK_READ = 2, MARK_SEEK = 3 };
void stream_main(struct bench_ctx *c);

/* Adapter contract, one per decoder:
 * dec_open: allocate (malloc) and initialise one decoder. 0 = ok.
 * dec_frame: decode the next frame from in[0..avail). Set *used (bytes to advance; 0 = stop).
 *   Writes interleaved 16-bit PCM to pcm (room for 2 * 1152 shorts) and returns samples per
 *   channel (> 0), 0 when the call produced no PCM, or < 0 to stop. Sets *ch and *rate when > 0. */
int dec_open(void);
int dec_frame(const unsigned char *in, unsigned long avail, unsigned long *used, short *pcm, int *ch,
              long *rate);

#ifdef __cplusplus
}
#endif
#endif
