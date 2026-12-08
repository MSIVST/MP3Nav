@ Startup for the bare-metal MP3 benchmark: ARM state, System mode set by the runner.
        .syntax unified
        .arm
        .section .text.start, "ax", %progbits
        .global _start
        .type   _start, %function
_start:
        ldr     sp, =__stack_top
        bl      bench_main
        .global bench_done
        .type   bench_done, %function
bench_done:
        b       bench_done
        .pool
