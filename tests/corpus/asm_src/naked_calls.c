/* A naked function with no epilogue. The last call never returns. */
extern void first(unsigned x, void *data);
extern void finish(unsigned x, unsigned y) __attribute__((noreturn));

__attribute__((naked, noreturn)) void handoff(unsigned x, void *data) {
#if MUTANT == 3
    __asm__ volatile("push {r4}");
#endif
#if MUTANT == 1
    first(18, data);
#else
    first(17, data);
#endif
#if MUTANT == 2
    finish(x, 43);
#else
    finish(x, 42);
#endif
}

/* These have no such straight-line interpretation. */
__attribute__((naked, noreturn)) void falls_off(void) {
    first(23, 0);
}
__attribute__((naked, noreturn)) void mixed(unsigned x) {
    __asm__ volatile("nop");
    finish(x, 42);
}
__attribute__((naked, noreturn)) void partial(unsigned x) {
    if (x) finish(x, 42);
}
