/* Code that relies on more than the library promises of the functions of `more.c`, or on
 * something else: each is what a compiler would make of the function if a new block were
 * aligned on more than its size allows, tested later than it is, or another's (see
 * `alloc_align.rs`).  `atleast` relies on what is promised and no more. */
        .syntax unified
        .cpu cortex-m4
        .thumb
        .text
        .macro fn name
        .global \name
        .type \name, %function
        .thumb_func
\name:
        .endm

        fn odd
        push    {r3, lr}
        movs    r0, #16
        bl      malloc
        cbz     r0, 1f
        movs    r3, #0
        adds    r2, r0, #2
        strd    r3, r3, [r2]
1:      pop     {r3, pc}
        .size odd, . - odd

        fn early
        push    {r3, lr}
        movs    r0, #8
        bl      malloc
        movs    r3, #0
        strd    r3, r3, [r0]
        pop     {r3, pc}
        .size early, . - early

        fn a4
        push    {r3, lr}
        movs    r1, #8
        movs    r0, #4
        bl      aligned_alloc
        cbz     r0, 2f
        bl      keep
        movs    r0, #0
1:      pop     {r3, pc}
2:      movs    r0, #9
        b       1b
        .size a4, . - a4

        fn sized
        push    {r3, lr}
        bl      malloc
        cbz     r0, 1f
        movs    r3, #0
        strd    r3, r3, [r0]
1:      pop     {r3, pc}
        .size sized, . - sized

        fn foreign
        push    {r4, lr}
        movs    r0, #8
        bl      malloc
        mov     r4, r0
        bl      other
        cbz     r4, 2f
        cbz     r0, 3f
        movs    r3, #0
        strd    r3, r3, [r0]
        mov     r0, r4
1:      pop     {r4, pc}
2:      movs    r0, #0
        b       1b
3:      movs    r0, #0
        b       1b
        .size foreign, . - foreign

        fn a16
        push    {r3, lr}
        movs    r0, #64
        bl      malloc
        cbz     r0, 2f
        bl      keep
        movs    r0, #0
1:      pop     {r3, pc}
2:      movs    r0, #9
        b       1b
        .size a16, . - a16

        fn c2
        push    {r3, lr}
        movs    r1, #2
        movs    r0, #1
        bl      calloc
        cbz     r0, 2f
        bl      keep
        movs    r0, #0
1:      pop     {r3, pc}
2:      movs    r0, #9
        b       1b
        .size c2, . - c2

        fn r2
        push    {r3, lr}
        movs    r1, #2
        bl      realloc
        cbz     r0, 2f
        bl      keep
        movs    r0, #0
1:      pop     {r3, pc}
2:      movs    r0, #9
        b       1b
        .size r2, . - r2

        fn atleast
        cmp     r0, #7
        bls     2f
        push    {r3, lr}
        bl      malloc
        cbz     r0, 1f
        movs    r3, #0
        strd    r3, r3, [r0]
1:      pop     {r3, pc}
2:      movs    r0, #0
        bx      lr
        .size atleast, . - atleast
