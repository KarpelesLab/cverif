/* A basic asm before an extended one is part of the same naked body. */
unsigned anchor;
unsigned other;
struct pair { unsigned first, second; };
#ifndef MUTANT
#define MUTANT 0
#endif
#if MUTANT == 2
#define OBJECT other
#else
#define OBJECT anchor
#endif
#if MUTANT == 3
#define OFFSET 5
#else
#define OFFSET 4
#endif

__attribute__((naked)) void load_addresses(void) {
#if MUTANT == 1
    __asm volatile ("mov r3, r1");
#else
    __asm volatile ("mov r3, r0");
#endif
    __asm volatile (
        "ldr r0, =%[object]\n"
        "ldr r1, =%[offset]\n"
        "ldr r2, =%[field]\n"
        "bx lr\n"
        :
        : [object] "i" (&OBJECT),
          [offset] "i" ((unsigned)&anchor + OFFSET),
          [field] "i" (&((struct pair *)0x4000AB00)->second));
}
