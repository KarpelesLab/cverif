/* vf_fill of vla_frame.c, as a compiler for ARMv6-M could write it.
 *   MUTANT 1: the stack pointer is never moved: the array lies below it.
 *   MUTANT 2: the stack pointer is not restored when the callee returns zero.
 *   MUTANT 3: the stack pointer is left 8 bytes low at return.
 *   MUTANT 4: the stack pointer is moved 8 bytes less than the array needs.
 *   MUTANT 5: the array is allocated without its last element (rounded down, not up).
 *   MUTANT 6: the last element is stored one slot too low.
 */
        .syntax unified
        .cpu cortex-m0plus
        .thumb
        .text
        .align 1
        .global vf_fill
        .thumb_func
        .type vf_fill, %function
vf_fill:
        push    {r4, r5, r7, lr}
        add     r7, sp, #0
        lsls    r3, r0, #2
#if MUTANT == 5
        lsrs    r3, r3, #3
#else
        adds    r3, #11
        lsrs    r3, r3, #3
#endif
        lsls    r3, r3, #3
        mov     r2, sp
        subs    r2, r2, r3
#if MUTANT == 4
        movs    r3, r2
        adds    r3, #8
        mov     sp, r3
#elif MUTANT != 1
        mov     sp, r2
#endif
        str     r1, [r2]
        lsls    r3, r0, #2
#if MUTANT == 6
        subs    r3, #4
#endif
        str     r1, [r2, r3]
        adds    r1, r0, #1
        mov     r0, r2
        bl      sink
#if MUTANT == 2
        cmp     r0, #0
        beq     1f
        mov     sp, r7
1:
        pop     {r4, r5, r7, pc}
#elif MUTANT == 3
        mov     sp, r7
        pop     {r4, r5, r7}
        pop     {r3}
        sub     sp, #8
        bx      r3
#else
        mov     sp, r7
        pop     {r4, r5, r7, pc}
#endif
        .size vf_fill, .-vf_fill
