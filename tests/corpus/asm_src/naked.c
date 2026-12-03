/* A function written in assembly inside a C file (as MicroPython's nlr_push is), and a C
 * caller of it.  MUTANT n builds a binary that differs from this text:
 *   1: one register is not saved        2: a register is saved at the wrong offset
 *   3: two stores are exchanged         4: another register is saved in its place
 *   5: the tail jump goes elsewhere     6: an instruction is added
 */
#ifndef MUTANT
#define MUTANT 0
#endif
struct ctx { void *prev; void *val; unsigned regs[10]; };
unsigned save_tail(struct ctx *c);
unsigned other_tail(struct ctx *c);

__attribute__((naked)) unsigned save_ctx(struct ctx *c) {
    __asm volatile (
        "str    r4, [r0, #12]       \n"
        "str    r5, [r0, #16]       \n"
#if MUTANT == 3
        "str    r7, [r0, #24]       \n"
        "str    r6, [r0, #20]       \n"
#elif MUTANT == 1
        "str    r6, [r0, #20]       \n"
#elif MUTANT == 2
        "str    r6, [r0, #20]       \n"
        "str    r7, [r0, #28]       \n"
#elif MUTANT == 4
        "str    r6, [r0, #20]       \n"
        "str    r5, [r0, #24]       \n"
#else
        "str    r6, [r0, #20]       \n" // store r6
        "str    r7, [r0, #24]       \n" /* store r7 */
#endif
#if !defined(__thumb2__)
        "mov    r1, r8              \n"
        "str    r1, [r0, #28]       \n"
        "mov    r1, lr              \n"
        "str    r1, [r0, #8]        \n"
        "mov    r2, #0              \n" /* the older syntax: this is `movs` */
#else
        "str    r8, [r0, #28]       \n"
        "str    lr, [r0, #8]        \n"
#endif
#if MUTANT == 6 && defined(__thumb2__)
        "adds   r0, #4              \n"
#elif MUTANT == 6
        "add    r0, #4              \n"
#endif
#if MUTANT == 5
        "b      other_tail          \n"
#else
        "b      save_tail           \n"
#endif
        );
}

unsigned use(struct ctx *c) {
    if (save_ctx(c) == 0) {
        return 1;
    }
    return 2;
}
