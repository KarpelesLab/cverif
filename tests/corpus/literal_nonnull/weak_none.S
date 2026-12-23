/* Five undefined weak symbols, of which two (`d`, `e`) are named by `R_ARM_NONE` only: a
 * relocation that applies nothing, so no byte of the object depends on where the link
 * puts them or on whether it defines them.  The functions are those of `weak_none.c`, as
 * GCC compiles them.  The last instruction of the section has such a relocation too.
 *
 * MUTANT:  `third` returns 80 for 79 where the link leaves `c` undefined.
 * APPLIED: `d` and `e` are also the values of two words (`R_ARM_ABS32`), which do depend
 *          on them: five symbols to verify the object for.
 * NAMED:   nothing here; `weak_none.c` then names `d` and `e` (see there). */
    .syntax unified
    .thumb
    .text
    .weak   a
    .weak   b
    .weak   c
    .weak   d
    .weak   e
    .global first
    .type   first, %function
    .thumb_func
first:
    .reloc  ., R_ARM_NONE, d
    ldr     r3, 1f
    cmp     r3, #0
    it      eq
    moveq   r0, #77
    bx      lr
    .balign 4
1:  .word   a
    .size   first, .-first
    .global second
    .type   second, %function
    .thumb_func
second:
    ldr     r3, 1f
    cmp     r3, #0
    it      eq
    moveq   r0, #78
    bx      lr
    .balign 4
1:  .word   b
    .size   second, .-second
#ifdef APPLIED
    .word   d
    .word   e
#endif
    .global third
    .type   third, %function
    .thumb_func
third:
    ldr     r3, 1f
    cmp     r3, #0
    beq     2f
    bx      lr
    .balign 4
1:  .word   c
2:
#ifdef MUTANT
    movs    r0, #80
#else
    movs    r0, #79
#endif
    .reloc  ., R_ARM_NONE, e
    bx      lr
    .size   third, .-third
