/* armcc_switch.c as ARM Compiler 5 compiles it for Thumb-1: the switch value in r3, a call of
   a switch helper, and the table after the call.  ARM's library is not available here: the
   helpers are written to the behaviour of __ARM_common_switch8 (the byte at t = LR & ~1 is
   the number of cases N, the N case entries and the default entry follow, and the helper
   goes to t + 1 + 2 * entry; every register but r3 and the flags is preserved) and of a
   sibling with halfword entries.  MUTANT selects a wrong binary (0: none). */

    .syntax unified
    .thumb
    .text

    .global __ARM_common_switch8
    .type __ARM_common_switch8, %function
    .thumb_func
__ARM_common_switch8:
#if MUTANT == 4
    push {r4}               /* uses r5 without saving it */
#else
    push {r4, r5}
#endif
    mov r4, lr
    subs r4, r4, #1         /* t: the address of N */
    ldrb r5, [r4]           /* N */
    adds r4, r4, #1         /* t + 1: the entries */
    cmp r3, r5
    bcc 1f
#if MUTANT == 5
    subs r5, r5, #1         /* the default is the last case */
#elif MUTANT == 6
    adds r5, r5, #1         /* the default is past the table */
#endif
    ldrb r3, [r4, r5]       /* the default entry */
    b 2f
1:  ldrb r3, [r4, r3]
2:  lsls r3, r3, #1
    adds r3, r4, r3
#if MUTANT == 3
    movs r1, #0             /* clobbers r1 */
#endif
#if MUTANT == 4
    pop {r4}
#else
    pop {r4, r5}
#endif
    bx r3
    .size __ARM_common_switch8, . - __ARM_common_switch8

/* Halfword entries: N at t, the entries from t + 2, and the helper goes to t + 2 * entry. */
    .global __ARM_common_switch16
    .type __ARM_common_switch16, %function
    .thumb_func
__ARM_common_switch16:
    push {r4, r5}
    mov r4, lr
    subs r4, r4, #1         /* t */
    ldrh r5, [r4]           /* N */
    cmp r3, r5
    bcc 1f
    movs r3, r5
1:  adds r3, r3, #1
    lsls r3, r3, #1
    ldrh r3, [r4, r3]       /* the entry at t + 2 + 2 * i */
    lsls r3, r3, #1
    adds r3, r4, r3
    adds r3, r3, #1
    pop {r4, r5}
    bx r3
    .size __ARM_common_switch16, . - __ARM_common_switch16

    .global count
    .type count, %function
    .thumb_func
count:
    push {r4, lr}
    movs r2, #0
    movs r4, #0
.Lloop:
    cmp r2, r1
    bge .Lend
    ldrb r3, [r0, r2]
    bl __ARM_common_switch8
.Lt4:
    .byte 3
    .byte (.L4_0 - .Lt4) / 2
    .byte (.L4_1 - .Lt4) / 2
#if MUTANT == 8
    .byte (.L4_d - .Lt4) / 2
#else
    .byte (.L4_2 - .Lt4) / 2
#endif
    .byte (.L4_d - .Lt4) / 2
    .byte 0
.L4_0:
    adds r4, r4, #1
    b .Lnext
.L4_1:
    adds r4, r4, #3
    b .Lnext
.L4_2:
    subs r4, r4, #1
    b .Lnext
.L4_d:
    movs r3, #5
    eors r4, r3
.Lnext:
    adds r2, r2, #1
    b .Lloop
.Lend:
    movs r0, r4
    pop {r4, pc}
    .size count, . - count

    .global classify
    .type classify, %function
    .thumb_func
classify:
    push {r4, lr}
    movs r3, r0
    bl __ARM_common_switch8
.Lt1:
#if MUTANT == 2
    .byte 3
#else
    .byte 4
#endif
    .byte (.L1_0 - .Lt1) / 2
    .byte (.L1_1 - .Lt1) / 2
#if MUTANT == 1
    .byte (.L1_1 - .Lt1) / 2
#else
    .byte (.L1_2 - .Lt1) / 2
#endif
    .byte (.L1_1 - .Lt1) / 2
    .byte (.L1_d - .Lt1) / 2
.L1_0:
    movs r0, #10
    pop {r4, pc}
.L1_1:
    movs r0, #20
    pop {r4, pc}
.L1_2:
    movs r0, #30
    pop {r4, pc}
.L1_d:
    movs r0, #1
    negs r0, r0
    pop {r4, pc}
    .size classify, . - classify

    .global pick
    .type pick, %function
    .thumb_func
pick:
    push {r4, lr}
    movs r3, r0
    bl __ARM_common_switch8
.Lt2:
    .byte 3
    .byte (.L2_0 - .Lt2) / 2
    .byte (.L2_1 - .Lt2) / 2
    .byte (.L2_2 - .Lt2) / 2
    .byte (.L2_d - .Lt2) / 2
    .byte 0
.L2_0:
    adds r0, r1, r2
    pop {r4, pc}
.L2_1:
    subs r0, r1, r2
    pop {r4, pc}
.L2_2:
    movs r0, r2
    pop {r4, pc}
.L2_d:
    movs r0, r1
    pop {r4, pc}
    .size pick, . - pick

    .global wide
    .type wide, %function
    .thumb_func
wide:
    push {r4, lr}
    movs r3, r0
    bl __ARM_common_switch16
.Lt3:
    .hword 3
    .hword (.L3_0 - .Lt3) / 2
#if MUTANT == 7
    .hword (.L3_2 - .Lt3) / 2
#else
    .hword (.L3_1 - .Lt3) / 2
#endif
    .hword (.L3_2 - .Lt3) / 2
    .hword (.L3_d - .Lt3) / 2
.L3_0:
    movs r0, r1
    pop {r4, pc}
.L3_1:
    adds r0, r1, #1
    pop {r4, pc}
.L3_2:
    adds r0, r1, #2
    pop {r4, pc}
.L3_d:
    movs r0, #0
    pop {r4, pc}
    .size wide, . - wide
