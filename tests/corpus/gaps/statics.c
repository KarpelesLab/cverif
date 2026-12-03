/* Local statics of one name and size in several functions: GCC names them `acc.N` in an
 * order of its own.  The mutants build the binary with file-scope objects under those
 * names, used as the variants say. */
#ifndef MUTANT
#define MUTANT 0
#endif

#if MUTANT == 0
int g(int x) {
    static int acc;
    acc += x;
    return acc;
}
unsigned h(unsigned x) {
    static unsigned acc;
    acc += x;
    return acc;
}
#else
/* 1: each its own (the source's meaning); 2: swapped (the same meaning: they are private);
 * 3: both use the first; 4: the second starts at 5; 5: g also writes the second. */
__attribute__((used)) static int first __asm__("acc.70") = 0;
#if MUTANT == 4
__attribute__((used)) static unsigned second __asm__("acc.71") = 5;
#else
__attribute__((used)) static unsigned second __asm__("acc.71");
#endif
#if MUTANT == 2
#define G second
#define H first
#elif MUTANT == 3
#define G first
#define H first
#else
#define G first
#define H second
#endif
int g(int x) {
    G += x;
#if MUTANT == 5
    H = 1;
#endif
    return G;
}
unsigned h(unsigned x) {
    H += x;
    return H;
}
#endif
int k(int x) {
    static short acc;
    static short other;
    acc += x;
    other ^= acc;
    return other;
}
