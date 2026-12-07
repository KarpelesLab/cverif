/* switch_buf.c's `buf` as ARM Compiler 5 compiles it for Thumb-1: each switch calls
   __ARM_common_switch8 (armcc_switch.S) with the value in r3, and the table of cases follows
   the call.  r6 adds up the values, r5 is the error flag, and `out` is at sp.  MUTANT
   selects another binary, as in switch_buf.c (0: none). */

    .syntax unified
    .thumb
    .text

    .macro MAP n
    lsls r3, r3, #28
    lsrs r3, r3, #28
    bl __ARM_common_switch8
.Lt\n:
    .byte 12
    .byte (.L\n\()_0 - .Lt\n) / 2, (.L\n\()_1 - .Lt\n) / 2, (.L\n\()_2 - .Lt\n) / 2
    .byte (.L\n\()_3 - .Lt\n) / 2, (.L\n\()_4 - .Lt\n) / 2, (.L\n\()_5 - .Lt\n) / 2
    .byte (.L\n\()_6 - .Lt\n) / 2, (.L\n\()_7 - .Lt\n) / 2, (.L\n\()_8 - .Lt\n) / 2
    .byte (.L\n\()_9 - .Lt\n) / 2, (.L\n\()_10 - .Lt\n) / 2, (.L\n\()_11 - .Lt\n) / 2
    .byte (.L\n\()_d - .Lt\n) / 2
    .align 1
.L\n\()_0:  adds r6, #3
    b .Lj\n
.L\n\()_1:  adds r6, #5
    b .Lj\n
.L\n\()_2:  adds r6, #7
    b .Lj\n
.L\n\()_3:  adds r6, #11
    b .Lj\n
.L\n\()_4:  adds r6, #13
    b .Lj\n
.L\n\()_5:  adds r6, #17
    b .Lj\n
.L\n\()_6:  adds r6, #19
    b .Lj\n
.L\n\()_7:  adds r6, #23
    b .Lj\n
.L\n\()_8:  adds r6, #29
    b .Lj\n
.L\n\()_9:  adds r6, #31
    b .Lj\n
.L\n\()_10: adds r6, #37
    b .Lj\n
.L\n\()_11: adds r6, #41
    b .Lj\n
.L\n\()_d:  movs r5, #1
.Lj\n:
    .endm

    .global buf
    .type buf, %function
    .thumb_func
buf:
    push {r4, r5, r6, r7, lr}
    sub sp, #12
    movs r4, r0                 /* a */
    movs r7, r1                 /* b */
    str r2, [sp, #4]            /* c */
    str r3, [sp, #8]            /* d */
    movs r5, #0                 /* err */
    movs r6, #0                 /* v */
    movs r3, r4
    MAP 1
    movs r3, r7
    MAP 2
    ldr r3, [sp, #4]
    MAP 3
    ldr r3, [sp, #8]
    MAP 4
    mov r2, sp
    cmp r5, #0
    beq 1f
    movs r3, #0
    strb r3, [r2, #0]
#if MUTANT == 2
    movs r3, #0xfe
#else
    movs r3, #0xff
#endif
#if MUTANT != 4
    strb r3, [r2, #1]
#endif
#if MUTANT == 3
    movs r1, #3
#else
    movs r1, #2
#endif
    b 2f
1:  strb r4, [r2, #0]
#if MUTANT == 1
    strb r7, [r2, #1]
#endif
    movs r1, #1
2:  movs r0, r6
    bl send
    add sp, #12
    pop {r4, r5, r6, r7, pc}
    .size buf, . - buf

/* The callee, only there to link. */
    .global send
    .type send, %function
    .thumb_func
send:
    bx lr
    .size send, . - send
