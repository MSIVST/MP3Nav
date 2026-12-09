/* MP3Nav-RS run-on-stack variants (spec/SPEC.md section 6.1), compatible with MP3Nav's
 * mp3nav_onstack.h. Each variant passes a job to ros, which runs it with sp at
 * (stack_base + 4 * stack_words) & ~7, and returns what its plain call returns. A null ros is an
 * argument error. */
#ifndef MP3NAV_RS_ONSTACK_H
#define MP3NAV_RS_ONSTACK_H

#include <stddef.h>
#include "mp3nav_rs.h"

#ifdef __cplusplus
extern "C" {
#endif

#define MP3NAV_ONSTACK_WORDS 1024u   /* 4 KB: twice the interim T7 gate */
typedef void (*mp3nav_job_fn)(void *arg);
typedef void (*mp3nav_run_on_stack_fn)(mp3nav_job_fn fn, void *arg,
                                       void *stack_base, unsigned long stack_words);
mp3nav_result mp3nav_open_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                                  mp3nav_stream **out, void *mem, size_t memsize,
                                  void *datasource, const mp3nav_callbacks *cb);
int mp3nav_read_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                        mp3nav_stream *s, short *pcm, int capacity);
int mp3nav_seek_onstack(mp3nav_run_on_stack_fn ros, void *stack, unsigned long stack_words,
                        mp3nav_stream *s, long long sample);

#ifdef __cplusplus
}
#endif
#endif
