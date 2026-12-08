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
