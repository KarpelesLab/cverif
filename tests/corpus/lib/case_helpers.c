/* The switch dispatchers cases.S calls, defined by the program itself as naked functions
   with the code of libgcc's (issue #118), and ARM Compiler 5's __ARM_common_switch8 as
   tests/corpus/hww/armcc_switch.S writes it.  LIBGCC: libgcc's own are linked instead (all
   but __ARM_common_switch8).  EVIL selects a wrong dispatcher: 1 sqi always reads the first
   entry, 2 uqi reads the entry after the right one, 3 shi reads its entry unsigned, 4 uhi
   overwrites the register its caller saved, 5 si goes 4 bytes past the entry's target,
   6 __ARM_common_switch8 goes to the last case for its default, 7 shi reads the entry after
   the right one. */
#ifndef LIBGCC
__attribute__((naked)) void __gnu_thumb1_case_sqi(void) {
    __asm__ volatile(".syntax unified\n\t" "push {r1}\n\t" "mov r1, lr\n\t" "lsrs r1, r1, #1\n\t" "lsls r1, r1, #1\n\t"
#if EVIL == 1
    "movs r0, #0\n\t"
#endif
    "ldrsb r1, [r1, r0]\n\t"
    "lsls r1, r1, #1\n\t" "add lr, r1\n\t" "pop {r1}\n\t" "bx lr\n\t" ".2byte 0x46c0\n\t");
}

__attribute__((naked)) void __gnu_thumb1_case_uqi(void) {
    __asm__ volatile(".syntax unified\n\t" "push {r1}\n\t" "mov r1, lr\n\t" "lsrs r1, r1, #1\n\t" "lsls r1, r1, #1\n\t"
#if EVIL == 2
    "adds r1, r1, #1\n\t"
#endif
    "ldrb r1, [r1, r0]\n\t" "lsls r1, r1, #1\n\t" "add lr, r1\n\t" "pop {r1}\n\t" "bx lr\n\t" ".2byte 0x46c0\n\t");
}

__attribute__((naked)) void __gnu_thumb1_case_shi(void) {
    __asm__ volatile(".syntax unified\n\t" "push {r0, r1}\n\t" "mov r1, lr\n\t" "lsrs r1, r1, #1\n\t" "lsls r0, r0, #1\n\t"
    "lsls r1, r1, #1\n\t"
#if EVIL == 7
    "adds r0, r0, #2\n\t"
#endif
#if EVIL == 3
    "ldrh r1, [r1, r0]\n\t"
#else
    "ldrsh r1, [r1, r0]\n\t"
#endif
    "lsls r1, r1, #1\n\t" "add lr, r1\n\t" "pop {r0, r1}\n\t" "bx lr\n\t");
}

__attribute__((naked)) void __gnu_thumb1_case_uhi(void) {
    __asm__ volatile(".syntax unified\n\t" "push {r0, r1}\n\t" "mov r1, lr\n\t" "lsrs r1, r1, #1\n\t" "lsls r0, r0, #1\n\t"
    "lsls r1, r1, #1\n\t" "ldrh r1, [r1, r0]\n\t" "lsls r1, r1, #1\n\t" "add lr, r1\n\t"
#if EVIL == 4
    "str r1, [sp, #8]\n\t"
#endif
    "pop {r0, r1}\n\t" "bx lr\n\t");
}

__attribute__((naked)) void __gnu_thumb1_case_si(void) {
    __asm__ volatile(".syntax unified\n\t" "push {r0, r1}\n\t" "mov r1, lr\n\t" "adds r1, #2\n\t" "lsrs r1, r1, #2\n\t"
    "lsls r0, r0, #2\n\t" "lsls r1, r1, #2\n\t" "ldr r0, [r1, r0]\n\t" "adds r0, r0, r1\n\t"
#if EVIL == 5
    "adds r0, r0, #4\n\t"
#endif
    "mov lr, r0\n\t" "pop {r0, r1}\n\t" "mov pc, lr\n\t" ".2byte 0x46c0\n\t");
}
#endif

__attribute__((naked)) void __ARM_common_switch8(void) {
    __asm__ volatile(".syntax unified\n\t" "push {r4, r5}\n\t" "mov r4, lr\n\t" "subs r4, r4, #1\n\t" "ldrb r5, [r4]\n\t"
    "adds r4, r4, #1\n\t" "cmp r3, r5\n\t"
#if EVIL == 6
    "bls 1f\n\t" "subs r5, r5, #1\n\t"
#else
    "bcc 1f\n\t"
#endif
    "ldrb r3, [r4, r5]\n\t" "b 2f\n\t" "1: ldrb r3, [r4, r3]\n\t" "2: lsls r3, r3, #1\n\t" "adds r3, r4, r3\n\t"
    "pop {r4, r5}\n\t" "bx r3\n\t");
}
