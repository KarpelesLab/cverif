/* Inline assembly inside C functions, compared as blocks of instructions:
 *   jump:  a statement that never falls through (it restores registers and returns
 *          through the saved link register), with a register operand;
 *   reset: `ldr sp, =symbol` as the first thing a naked function does.
 * MUTANT n builds a binary that differs from this text:
 *   1: an instruction of the block is changed     2: a store before the block is dropped
 *   3: the block gets another operand             4: the update of `top` is dropped
 *   5: the stack pointer is loaded from elsewhere 6: another value is stored after it
 *   7: another function is called                 8: an instruction is added to the block
 */
#ifndef MUTANT
#define MUTANT 0
#endif
struct ctx { struct ctx *prev; void *val; unsigned regs[10]; };
struct ctx *top;
extern unsigned _estack, _other;
int flag;
void fail(void *v);
void start(void);
void other(void);

__attribute__((noreturn)) void jump(void *val) {
    struct ctx *t = top;
    if (t == 0) {
        fail(val);
    }
#if MUTANT != 2
    t->val = val;
#endif
#if MUTANT != 4
    top = t->prev;
#endif
    __asm volatile (
        "mov    r0, %0              \n"
        "ldr    r4, [r0, #12]       \n"
#if MUTANT == 1
        "ldr    r5, [r0, #20]       \n"
#else
        "ldr    r5, [r0, #16]       \n"
#endif
#if MUTANT == 8
        "ldr    r6, [r0, #20]       \n"
#endif
#if !defined(__thumb2__)
        "ldr    r1, [r0, #44]       \n"
        "mov    r13, r1             \n"
        "ldr    r1, [r0, #8]        \n"
        "mov    lr, r1              \n"
#else
        "ldr    r13, [r0, #44]      \n"
        "ldr    lr, [r0, #8]        \n"
#endif
        "movs   r0, #1              \n"
        "bx     lr                  \n"
        :
#if MUTANT == 3
        : "r" (t->prev)
#else
        : "r" (t)
#endif
        : "memory"
        );
    __builtin_unreachable();
}

#if defined(__thumb2__) /* `ldr sp, =x` needs Thumb-2 */
void reset(void) __attribute__((naked));
void reset(void) {
#if MUTANT == 5
    __asm volatile ("ldr sp, =_other");
#else
    __asm volatile ("ldr sp, =_estack");
#endif
    flag = MUTANT == 6 ? 2 : 1;
#if MUTANT == 7
    other();
#else
    start();
#endif
}
#endif
