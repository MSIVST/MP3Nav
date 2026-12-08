/* Benchmark adapter: MP3Nav frame API (hardened Rockbox libMAD). */
#include <stdlib.h>
#include "mp3nav_rs_frame.h"
#include "bench.h"

static mp3nav_frame_dec *dec;

int dec_open(void)
{
   size_t n = mp3nav_frame_memsize();
   void *m = malloc(n);
   dec = m ? mp3nav_frame_init(m, n) : 0;
   return dec ? 0 : -1;
}

int dec_frame(const unsigned char *in, unsigned long avail, unsigned long *used, short *pcm, int *ch,
              long *rate)
{
   size_t u = 0;
   mp3nav_frame_info info;
   int n = mp3nav_frame_decode(dec, in, avail, &u, pcm, 2 * 1152, &info);
   *used = u;
   if (n > 0) {
      *ch = info.channels;
      *rate = info.rate;
      return n;
   }
   if (n == MP3NAV_FRAME_TRUNCATED)    /* no complete frame left */
      *used = 0;
   return 0;                           /* bad/unsupported frame: skipped (*used >= 1) */
}
