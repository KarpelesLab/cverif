/* vr_dot of vla_round.c, as gcc for ARMv7-M writes the store into an array of computed size
 * (MicroPython's mp_import_from): the array's address is kept as `sp >> 3`, and the byte is
 * stored at `n + (that << 3)`, which is the array's address only because the stack pointer
 * is a multiple of 8.
 *   MUTANT 1: the byte is stored 8 bytes too high.
 *   MUTANT 2: the array's size is rounded up to 4 bytes, not 8, so the stack pointer, and the
 *             array, may lie 4 bytes above the address rounded down to 8.
 */
        .syntax unified
        .cpu cortex-m3
        .thumb
        .text
        .align 1
        .global vr_dot
        .thumb_func
        .type vr_dot, %function
vr_dot:
        push    {r4, r5, r7, lr}
        add     r7, sp, #0
#if MUTANT == 2
        adds    r3, r0, #4
        bic     r3, r3, #3
#else
        adds    r3, r0, #8
        bic     r3, r3, #7
#endif
        sub     sp, sp, r3
        mov     r2, sp
        strb    r1, [r2]
        lsrs    r3, r2, #3
#if MUTANT == 1
        adds    r3, #1
#endif
        movs    r1, #46
        strb.w  r1, [r0, r3, lsl #3]
        adds    r1, r0, #1
        mov     r0, r2
        bl      sinkc
        mov     sp, r7
        pop     {r4, r5, r7, pc}
        .size vr_dot, .-vr_dot
