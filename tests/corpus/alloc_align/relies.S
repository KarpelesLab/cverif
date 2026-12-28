/* Code that relies on the alignment of what the allocation functions return, for the
 * functions of `alloc.c`: what GCC makes of them at -Os where the functions are its
 * built-ins, written out by hand so that the tests have it whatever a compiler chooses
 * (see `alloc_align.rs`).  A doubleword store (`strd`) faults at an address that is not a
 * multiple of 4; `low8` and `low4` return the low bits of the address as the constant 0. */
        .syntax unified
        .cpu    cortex-m4
        .thumb
        .text

        .global make
        .type   make, %function
        .thumb_func
make:
        push    {r3, lr}
        movs    r0, #8
        bl      malloc
        cbnz    r0, 1f
        ldr     r0, 2f
        bl      fail
1:      movs    r2, #0
        strd    r2, r2, [r0]
        pop     {r3, pc}
        .align  2
2:      .word   name
        .size   make, . - make

        .global ones
        .type   ones, %function
        .thumb_func
ones:
        push    {r3, lr}
        movs    r1, #4
        movs    r0, #2
        bl      calloc
        cbz     r0, 1f
        mov     r3, #0xffffffff
        strd    r3, r3, [r0]
1:      pop     {r3, pc}
        .size   ones, . - ones

        .global grown
        .type   grown, %function
        .thumb_func
grown:
        push    {r3, lr}
        movs    r1, #16
        bl      realloc
        cbz     r0, 1f
        movs    r3, #0
        strd    r3, r3, [r0, #8]
1:      pop     {r3, pc}
        .size   grown, . - grown

        .global aligned
        .type   aligned, %function
        .thumb_func
aligned:
        push    {r3, lr}
        movs    r1, #8
        movs    r0, #8
        bl      aligned_alloc
        cbz     r0, 1f
        movs    r3, #0
        strd    r3, r3, [r0]
1:      pop     {r3, pc}
        .size   aligned, . - aligned

        .global low8
        .type   low8, %function
        .thumb_func
low8:
        push    {r3, lr}
        movs    r0, #8
        bl      malloc
        cbz     r0, 2f
        bl      keep
        movs    r0, #0
1:      pop     {r3, pc}
2:      movs    r0, #9
        b       1b
        .size   low8, . - low8

        .global low4
        .type   low4, %function
        .thumb_func
low4:
        push    {r3, lr}
        movs    r0, #4
        bl      malloc
        cbz     r0, 2f
        bl      keep
        movs    r0, #0
1:      pop     {r3, pc}
2:      movs    r0, #9
        b       1b
        .size   low4, . - low4

        .global clear
        .type   clear, %function
        .thumb_func
clear:
        movs    r3, #0
        strd    r3, r3, [r0]
        bx      lr
        .size   clear, . - clear

        .section .rodata.str1.1, "aMS", %progbits, 1
name:   .asciz  "malloc"
