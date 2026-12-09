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

@ run_on_stack(fn, arg, stack_base, stack_words): calls fn(arg) with sp = (stack_base + 4 * stack_words)
@ & ~7, then restores sp. Declared %function, so that a Thumb caller reaches it with bx/blx in ARM
@ state; r4 (callee-saved) holds the caller's sp across the call. The caller's frame is 8-aligned
@ at the call, and so is the new sp.
        .section .text.run_on_stack, "ax", %progbits
        .global run_on_stack
        .type   run_on_stack, %function
run_on_stack:
        push    {r4, lr}
        mov     r4, sp
        add     r2, r2, r3, lsl #2
        bic     r2, r2, #7
        mov     sp, r2
        mov     r2, r0
        mov     r0, r1
        blx     r2
        mov     sp, r4
        pop     {r4, lr}
        bx      lr
        .size   run_on_stack, . - run_on_stack
