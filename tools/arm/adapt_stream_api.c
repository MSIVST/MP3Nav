/* Stream harness: the MP3Nav-RS stream API (SPEC 6.1). stream_main opens the whole input with
 * mp3nav_open_memory (or, with STREAM_ONSTACK, through the _onstack variants on a private stack and
 * a memory read callback), reads to the end (STREAM_FULL), then seeks to each target in turn and
 * reads STREAM_READS_AFTER_SEEK times. run_bench.py hooks stream_mark after every call. */
#include <stdlib.h>
#include <string.h>
#include "mp3nav_rs.h"
#include "mp3nav_rs_onstack.h"
#include "mp3nav_rs_frame.h"
#include "bench.h"

/* start.S, ARM state: the runner paints this region and reads back how far it was used. */
void run_on_stack(mp3nav_job_fn fn, void *arg, void *stack_base, unsigned long stack_words);
unsigned char stream_priv[4 * STREAM_PRIV_WORDS] __attribute__((aligned(8)));

void stream_mark(unsigned long seq, unsigned long kind, long result, unsigned long skipped)
    __attribute__((noinline));
void stream_mark(unsigned long seq, unsigned long kind, long result, unsigned long skipped)
{
   __asm__ volatile ("" : : "r" (seq), "r" (kind), "r" (result), "r" (skipped) : "memory");
}

struct memsrc { const unsigned char *p; unsigned long len, pos; int forward; };
static struct memsrc src;

static size_t ms_read(void *ptr, size_t size, size_t nmemb, void *ds)
{
   struct memsrc *m = ds;
   unsigned long n = (unsigned long)(size * nmemb);
   if (size == 0) return 0;
   if (n > m->len - m->pos) n = (m->len - m->pos) / size * size;
   memcpy(ptr, m->p + m->pos, n);
   m->pos += n;
   return n / size;
}

static int ms_seek(void *ds, long long off, int whence)
{
   struct memsrc *m = ds;
   if (m->forward) return -1;              /* a forward-only source (plan 4 task 5) */
   long long base = whence == 0 ? 0 : whence == 1 ? (long long)m->pos : whence == 2 ? (long long)m->len : -1;
   if (base < 0 || base + off < 0 || base + off > (long long)m->len) return -1;
   m->pos = (unsigned long)(base + off);
   return 0;
}

static int ms_close(void *ds) { (void)ds; return 0; }
static long ms_tell(void *ds) { return (long)((struct memsrc *)ds)->pos; }

static const mp3nav_callbacks cb = { ms_read, ms_seek, ms_close, ms_tell };

void stream_main(struct bench_ctx *c)
{
   struct stream_ctx *x = (struct stream_ctx *)STREAM_CTX;
   int onstack = (x->flags & STREAM_ONSTACK) != 0;
   int forward = (x->flags & STREAM_FORWARD) != 0;
   unsigned long window = x->window ? x->window : MP3NAV_DEFAULT_WINDOW;
   mp3nav_stream *s = 0;
   unsigned long seq = 0, sp, i, k;
   long long d;
   size_t n = mp3nav_memsize(window);
   void *mem;
   int r, ch;

   __asm__ volatile ("mov %0, sp" : "=r" (sp));
   c->sp_main = sp;                    /* the stack below this point is the library's */
   x->memsize = n;
   mem = malloc(n);
   if (!mem) { c->rc = -1; return; }
   src.p = c->in;
   src.len = c->in_len;
   src.pos = 0;
   src.forward = forward;
   stream_mark(seq++, MARK_BEGIN, 0, 0);
   if (onstack)
      r = mp3nav_open_onstack(run_on_stack, stream_priv, STREAM_PRIV_WORDS, &s, mem, n, &src, &cb);
   else if (!forward && window == MP3NAV_DEFAULT_WINDOW)
      r = mp3nav_open_memory(&s, mem, n, c->in, c->in_len);   /* the gates' runs: unchanged */
   else
      r = mp3nav_open(&s, mem, n, &src, &cb);                  /* replay: its window/seekability */
   x->open_rc = r;
   stream_mark(seq++, MARK_OPEN, r, r == MP3NAV_OK ? mp3nav_skipped_frames(s) : 0);
   if (r != MP3NAV_OK) return;
   ch = mp3nav_channels(s);
   d = mp3nav_duration(s);
   x->channels = ch;
   x->rate = mp3nav_rate(s);
   x->dur_lo = (unsigned long)d;
   x->dur_hi = (unsigned long)(d >> 32);
   x->exact = (unsigned long)mp3nav_duration_exact(s);
   stream_mark(seq++, MARK_BEGIN, 0, 0);   /* the queries above belong to no call */

   if (x->flags & STREAM_FULL) {
      for (;;) {
         if (c->out_cap - c->samples < 2 * MP3NAV_MAX_FRAME) { c->rc = -100; break; }
         short *pcm = c->out + c->samples;
         r = onstack ? mp3nav_read_onstack(run_on_stack, stream_priv, STREAM_PRIV_WORDS, s, pcm, MP3NAV_MAX_FRAME)
                     : mp3nav_read(s, pcm, MP3NAV_MAX_FRAME);
         stream_mark(seq++, MARK_READ, r, mp3nav_skipped_frames(s));
         if (r <= 0) { x->end_rc = r; break; }
         c->samples += (unsigned long)r * (unsigned long)ch;
         c->frames++;
      }
   }
   for (i = 0; i < x->n_seeks && i < STREAM_MAX_SEEKS && !c->rc; i++) {
      r = onstack ? mp3nav_seek_onstack(run_on_stack, stream_priv, STREAM_PRIV_WORDS, s, (long long)x->seeks[i])
                  : mp3nav_seek(s, (long long)x->seeks[i]);
      stream_mark(seq++, MARK_SEEK, r, mp3nav_skipped_frames(s));
      x->tells[i] = (unsigned long)mp3nav_tell(s);
      if (r != MP3NAV_OK) continue;
      for (k = 0; k < STREAM_READS_AFTER_SEEK; k++) {
         short *pcm = c->out + c->samples;
         if (c->out_cap - c->samples < 2 * MP3NAV_MAX_FRAME) { c->rc = -100; break; }
         r = onstack ? mp3nav_read_onstack(run_on_stack, stream_priv, STREAM_PRIV_WORDS, s, pcm, MP3NAV_MAX_FRAME)
                     : mp3nav_read(s, pcm, MP3NAV_MAX_FRAME);
         stream_mark(seq++, MARK_READ, r, mp3nav_skipped_frames(s));
         if (r <= 0) break;
         c->samples += (unsigned long)r * (unsigned long)ch;
      }
   }
   mp3nav_close(s);
   if (x->flags & STREAM_LINK) {          /* never run: keeps the rest of the C API in the link proof */
      mp3nav_frame_reset(0);
      x->open_rc = mp3nav_frame_decode_onstack(run_on_stack, stream_priv, STREAM_PRIV_WORDS, 0, 0, 0, 0, 0, 0, 0);
   }
}
