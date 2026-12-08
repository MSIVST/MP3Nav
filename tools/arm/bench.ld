/* Flat memory map for the Unicorn MP3 benchmark. The runner loads PT_LOAD segments at their
 * addresses (no copy-down), maps the heap and stack, and writes the input file and bench_ctx. */
ENTRY(_start)
MEMORY
{
  ROM   (rx)  : ORIGIN = 0x00100000, LENGTH = 1M
  RAM   (rwx) : ORIGIN = 0x00200000, LENGTH = 1M
  HEAP  (rw)  : ORIGIN = 0x00400000, LENGTH = 1M
  STACK (rw)  : ORIGIN = 0x00800000, LENGTH = 1M
}
SECTIONS
{
  .text   : { KEEP(*(.text.start)) *(.text .text.*) *(.glue_7 .glue_7t .vfp11_veneer .v4_bx) } > ROM
  .rodata : { *(.rodata .rodata.*) } > ROM
  .ARM.extab : { *(.ARM.extab*) } > ROM
  .ARM.exidx : { *(.ARM.exidx*) } > ROM
  .data   : { *(.data .data.*) } > RAM
  .bss (NOLOAD) : { *(.bss .bss.* COMMON) } > RAM
  __heap_start = ORIGIN(HEAP);
  __heap_end = ORIGIN(HEAP) + LENGTH(HEAP);
  __stack_bottom = ORIGIN(STACK);
  __stack_top = ORIGIN(STACK) + LENGTH(STACK);
}
