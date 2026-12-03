/* Literal loads written with their pc-relative offset, as hand-written thunks do. */
__attribute__((naked, used)) void litload(void) {
    __asm__ volatile(".syntax unified\n\t"
#if MUTANT == 1
                     "ldr r0, [pc, #8]\n\t" /* the word after the one the source loads */
#elif MUTANT == 3
                     "ldr r1, [pc, #4]\n\t"
#else
                     "ldr r0, [pc, #4]\n\t" /* Align(pc + 4, 4) + 4: the word below */
#endif
                     "bx lr\n\t"
                     "movs r0, r0\n\t"
                     "movs r0, r0\n\t"
#if MUTANT == 2
                     ".word 0xdeadbeee\n\t"
#else
                     ".word 0xdeadbeef\n\t"
#endif
                     ".word 0x12345678\n\t");
}

/* At an address that is not a multiple of four: the base is rounded down. */
__attribute__((naked, used)) void litload_odd(void) {
    __asm__ volatile(".syntax unified\n\t"
                     "movs r1, #1\n\t"
#if MUTANT == 4
                     "ldr r0, [pc, #0]\n\t"
#else
                     "ldr r0, [pc, #4]\n\t"
#endif
                     "bx lr\n\t"
                     "movs r0, r0\n\t"
                     ".word 0x0badf00d\n\t"
                     ".word 0xcafef00d\n\t");
}
