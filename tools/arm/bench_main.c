/* Bare-metal benchmark main: the whole file is in memory; decode it frame by frame straight into
 * the output buffer (no copy). bench_mark() is a no-op the runner hooks to time each call.
 * Built with -DBENCH_STREAM, bench_main runs the stream harness (adapt_stream_api.c) instead. */
#include <stddef.h>
#include <string.h>
#include "bench.h"

void bench_mark(unsigned long n) __attribute__((noinline));
void bench_mark(unsigned long n) { __asm__ volatile ("" : : "r" (n) : "memory"); }

/* Bump allocator over [__heap_start, __heap_end): free() is a no-op; the peak is reported. */
extern unsigned char __heap_start[], __heap_end[];
static unsigned char *heap_ptr = __heap_start;

void *malloc(size_t n)
{
   unsigned char *p = (unsigned char *)(((unsigned long)heap_ptr + 7) & ~7UL);
   if (n > (size_t)(__heap_end - p)) return 0;
   heap_ptr = p + n;
   ((struct bench_ctx *)BENCH_CTX)->heap_peak = (unsigned long)(heap_ptr - __heap_start);
   return p;
}
void free(void *p) { (void)p; }
void *calloc(size_t a, size_t b)
{
   void *p = malloc(a * b);
   if (p) memset(p, 0, a * b);
   return p;
}
void *realloc(void *old, size_t n)
{
   void *p = malloc(n);
   if (p && old) memcpy(p, old, n);   /* bump heap: old block is below p, copying n is in range */
   return p;
}

void bench_main(void) __attribute__((noinline));
void bench_main(void)
{
   struct bench_ctx *c = (struct bench_ctx *)BENCH_CTX;
#ifdef BENCH_STREAM
   stream_main(c);
#else
   unsigned long pos = 0, used;
   unsigned long sp;
   int ch = 0, n;
   long rate = 0;

   __asm__ volatile ("mov %0, sp" : "=r" (sp));
   c->sp_main = sp;
   c->rc = dec_open();
   bench_mark(0);
   if (c->rc) return;
   while (pos < c->in_len) {
      if (c->out_cap - c->samples < 2 * 1152) { c->rc = -100; break; }
      used = 0;
      n = dec_frame(c->in + pos, c->in_len - pos, &used, c->out + c->samples, &ch, &rate);
      bench_mark(c->frames + c->empty + 1);
      if (n < 0) { c->rc = n; break; }
      if (used == 0 || used > c->in_len - pos) break;
      pos += used;
      if (n > 0) {
         c->frames++;
         c->samples += (unsigned long)n * (unsigned long)ch;
         c->channels = ch;
         c->rate = rate;
      } else {
         c->empty++;
      }
   }
#endif
}
