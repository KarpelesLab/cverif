/* Issue #118: a switch that GCC for Cortex-M0 at -Os dispatches through
   __gnu_thumb1_case_uqi, which the program defines itself as a naked function with libgcc's
   code (unless LIBGCC: then libgcc's own is linked).  EVIL selects a wrong dispatcher of the
   program's: 1 reads the entry after the right one, 2 also stores the value to `g`, 3 also
   overwrites the register its caller saved below it. */
#ifndef LIBGCC
__attribute__((naked)) void __gnu_thumb1_case_uqi(void) {
    __asm__ volatile(".syntax unified\n\t"
    "push {r1}\n\t"
    "mov r1, lr\n\t"
    "lsrs r1, r1, #1\n\t"
    "lsls r1, r1, #1\n\t"
#if EVIL == 1
    "adds r1, r1, #1\n\t"
#elif EVIL == 2
    "ldr r1, =g\n\t"
    "str r0, [r1]\n\t"
    "mov r1, lr\n\t"
    "lsrs r1, r1, #1\n\t"
    "lsls r1, r1, #1\n\t"
#elif EVIL == 3
    "str r0, [sp, #4]\n\t"
#endif
    "ldrb r1, [r1, r0]\n\t"
    "lsls r1, r1, #1\n\t"
    "add lr, r1\n\t"
    "pop {r1}\n\t"
    "bx lr\n\t"
#if EVIL == 2
    ".ltorg\n\t"
#endif
    ".2byte 0x46c0\n\t");
}
#endif

extern volatile unsigned g;
void a(void); void b(void); void c(void); void d(void);
void e(void); void f(void); void h(void); void i(void);

int classify(unsigned char x) {
    switch (x) {
    case 0: a(); return 100;
    case 1: b(); return 3;
    case 2: c(); g = 7; return 55;
    case 3: d(); return -9;
    case 4: e(); g = 1; return 42;
    case 5: f(); return 0;
    case 6: h(); g = 99; return 8;
    case 7: i(); return 231;
    default: return -1;
    }
}
