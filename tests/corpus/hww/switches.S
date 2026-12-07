/* switches.c's `five` as ARM Compiler 5 compiles it for Thumb-1: each switch calls
   __ARM_common_switch8 (armcc_switch.S) with the value in r3, and the table of cases follows
   the call.  The cases leave the value in r0, and r7 adds them up.  MUTANT selects a wrong
   binary (0: none). */

    .syntax unified
    .thumb
    .text

    .global five
    .type five, %function
    .thumb_func
five:
    push {r4, r5, r6, r7, lr}
    movs r4, r0
    movs r5, r1
    movs r6, r2
    movs r7, #0
    movs r3, #15
    ands r3, r4
    bl __ARM_common_switch8
.Lt0:
    .byte 13
    .byte (.L0_0 - .Lt0) / 2
    .byte (.L0_1 - .Lt0) / 2
    .byte (.L0_2 - .Lt0) / 2
    .byte (.L0_3 - .Lt0) / 2
    .byte (.L0_4 - .Lt0) / 2
    .byte (.L0_5 - .Lt0) / 2
    .byte (.L0_6 - .Lt0) / 2
    .byte (.L0_7 - .Lt0) / 2
    .byte (.L0_8 - .Lt0) / 2
    .byte (.L0_9 - .Lt0) / 2
    .byte (.L0_10 - .Lt0) / 2
    .byte (.L0_11 - .Lt0) / 2
    .byte (.L0_12 - .Lt0) / 2
    .byte (.L0_d - .Lt0) / 2
    .byte 0
.L0_0:
    movs r0, #3
    b .Lj0
.L0_1:
    movs r0, #5
    b .Lj0
.L0_2:
    movs r0, #7
    b .Lj0
.L0_3:
    movs r0, #11
    b .Lj0
.L0_4:
    movs r0, #13
    b .Lj0
.L0_5:
    movs r0, #17
    b .Lj0
.L0_6:
    movs r0, #19
    b .Lj0
.L0_7:
    movs r0, #23
    b .Lj0
.L0_8:
    movs r0, #29
    b .Lj0
.L0_9:
    movs r0, #31
    b .Lj0
.L0_10:
    movs r0, #37
    b .Lj0
.L0_11:
    movs r0, #41
    b .Lj0
.L0_12:
    movs r0, #43
    b .Lj0
.L0_d:
    movs r0, #0
.Lj0:
    adds r7, r7, r0
    movs r3, #15
    ands r3, r5
    bl __ARM_common_switch8
.Lt1:
#if MUTANT == 2
    .byte 12                /* one case fewer: the values from 12 on go to case 12 */
#else
    .byte 13
#endif
    .byte (.L1_0 - .Lt1) / 2
    .byte (.L1_1 - .Lt1) / 2
    .byte (.L1_2 - .Lt1) / 2
    .byte (.L1_3 - .Lt1) / 2
    .byte (.L1_4 - .Lt1) / 2
    .byte (.L1_5 - .Lt1) / 2
    .byte (.L1_6 - .Lt1) / 2
    .byte (.L1_7 - .Lt1) / 2
    .byte (.L1_8 - .Lt1) / 2
    .byte (.L1_9 - .Lt1) / 2
    .byte (.L1_10 - .Lt1) / 2
    .byte (.L1_11 - .Lt1) / 2
    .byte (.L1_12 - .Lt1) / 2
    .byte (.L1_d - .Lt1) / 2
    .byte 0
.L1_0:
    movs r0, #3
    b .Lj1
.L1_1:
    movs r0, #5
    b .Lj1
.L1_2:
    movs r0, #7
    b .Lj1
.L1_3:
    movs r0, #11
    b .Lj1
.L1_4:
    movs r0, #13
    b .Lj1
.L1_5:
    movs r0, #17
    b .Lj1
.L1_6:
    movs r0, #19
    b .Lj1
.L1_7:
    movs r0, #23
    b .Lj1
.L1_8:
    movs r0, #29
    b .Lj1
.L1_9:
    movs r0, #31
    b .Lj1
.L1_10:
    movs r0, #37
    b .Lj1
.L1_11:
    movs r0, #41
    b .Lj1
.L1_12:
    movs r0, #43
    b .Lj1
.L1_d:
    movs r0, #0
.Lj1:
    adds r7, r7, r0
    movs r3, #15
    ands r3, r6
    bl __ARM_common_switch8
.Lt2:
    .byte 13
    .byte (.L2_0 - .Lt2) / 2
    .byte (.L2_1 - .Lt2) / 2
    .byte (.L2_2 - .Lt2) / 2
    .byte (.L2_3 - .Lt2) / 2
    .byte (.L2_4 - .Lt2) / 2
    .byte (.L2_5 - .Lt2) / 2
    .byte (.L2_6 - .Lt2) / 2
    .byte (.L2_7 - .Lt2) / 2
    .byte (.L2_8 - .Lt2) / 2
    .byte (.L2_9 - .Lt2) / 2
    .byte (.L2_10 - .Lt2) / 2
    .byte (.L2_11 - .Lt2) / 2
    .byte (.L2_12 - .Lt2) / 2
    .byte (.L2_d - .Lt2) / 2
    .byte 0
.L2_0:
    movs r0, #3
    b .Lj2
.L2_1:
    movs r0, #5
    b .Lj2
.L2_2:
    movs r0, #7
    b .Lj2
.L2_3:
    movs r0, #11
    b .Lj2
.L2_4:
    movs r0, #13
    b .Lj2
.L2_5:
    movs r0, #17
    b .Lj2
.L2_6:
    movs r0, #19
    b .Lj2
.L2_7:
#if MUTANT == 1
    movs r0, #24            /* a wrong value */
#else
    movs r0, #23
#endif
    b .Lj2
.L2_8:
    movs r0, #29
    b .Lj2
.L2_9:
    movs r0, #31
    b .Lj2
.L2_10:
    movs r0, #37
    b .Lj2
.L2_11:
    movs r0, #41
    b .Lj2
.L2_12:
    movs r0, #43
    b .Lj2
.L2_d:
    movs r0, #0
.Lj2:
    adds r7, r7, r0
    movs r3, #15
    ands r3, r4
    bl __ARM_common_switch8
.Lt3:
    .byte 13
    .byte (.L3_0 - .Lt3) / 2
    .byte (.L3_1 - .Lt3) / 2
    .byte (.L3_2 - .Lt3) / 2
    .byte (.L3_3 - .Lt3) / 2
#if MUTANT == 3
    .byte (.L3_5 - .Lt3) / 2     /* case 4 goes to case 5 */
#else
    .byte (.L3_4 - .Lt3) / 2
#endif
    .byte (.L3_5 - .Lt3) / 2
    .byte (.L3_6 - .Lt3) / 2
    .byte (.L3_7 - .Lt3) / 2
    .byte (.L3_8 - .Lt3) / 2
    .byte (.L3_9 - .Lt3) / 2
    .byte (.L3_10 - .Lt3) / 2
    .byte (.L3_11 - .Lt3) / 2
    .byte (.L3_12 - .Lt3) / 2
    .byte (.L3_d - .Lt3) / 2
    .byte 0
.L3_0:
    movs r0, #3
    b .Lj3
.L3_1:
    movs r0, #5
    b .Lj3
.L3_2:
    movs r0, #7
    b .Lj3
.L3_3:
    movs r0, #11
    b .Lj3
.L3_4:
    movs r0, #13
    b .Lj3
.L3_5:
    movs r0, #17
    b .Lj3
.L3_6:
    movs r0, #19
    b .Lj3
.L3_7:
    movs r0, #23
    b .Lj3
.L3_8:
    movs r0, #29
    b .Lj3
.L3_9:
    movs r0, #31
    b .Lj3
.L3_10:
    movs r0, #37
    b .Lj3
.L3_11:
    movs r0, #41
    b .Lj3
.L3_12:
    movs r0, #43
    b .Lj3
.L3_d:
    movs r0, #0
.Lj3:
    adds r7, r7, r0
    movs r3, #15
    ands r3, r5
    bl __ARM_common_switch8
.Lt4:
    .byte 13
    .byte (.L4_0 - .Lt4) / 2
    .byte (.L4_1 - .Lt4) / 2
    .byte (.L4_2 - .Lt4) / 2
    .byte (.L4_3 - .Lt4) / 2
    .byte (.L4_4 - .Lt4) / 2
    .byte (.L4_5 - .Lt4) / 2
    .byte (.L4_6 - .Lt4) / 2
    .byte (.L4_7 - .Lt4) / 2
    .byte (.L4_8 - .Lt4) / 2
    .byte (.L4_9 - .Lt4) / 2
    .byte (.L4_10 - .Lt4) / 2
    .byte (.L4_11 - .Lt4) / 2
    .byte (.L4_12 - .Lt4) / 2
#if MUTANT == 4
    .byte (.L4_12 - .Lt4) / 2    /* the default goes to case 12 */
#else
    .byte (.L4_d - .Lt4) / 2
#endif
    .byte 0
.L4_0:
    movs r0, #3
    b .Lj4
.L4_1:
    movs r0, #5
    b .Lj4
.L4_2:
    movs r0, #7
    b .Lj4
.L4_3:
    movs r0, #11
    b .Lj4
.L4_4:
    movs r0, #13
    b .Lj4
.L4_5:
    movs r0, #17
    b .Lj4
.L4_6:
    movs r0, #19
    b .Lj4
.L4_7:
    movs r0, #23
    b .Lj4
.L4_8:
    movs r0, #29
    b .Lj4
.L4_9:
    movs r0, #31
    b .Lj4
.L4_10:
    movs r0, #37
    b .Lj4
.L4_11:
    movs r0, #41
    b .Lj4
.L4_12:
    movs r0, #43
    b .Lj4
.L4_d:
    movs r0, #0
.Lj4:
    adds r7, r7, r0
    movs r0, r7
    pop {r4, r5, r6, r7, pc}
    .size five, . - five
