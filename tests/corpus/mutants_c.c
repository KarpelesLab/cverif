/* Mutants for the language features of cfeatures.c.  Each MUTANT value changes the behaviour
 * of exactly one function; the binary is verified against the unmodified source. */
#include <stdint.h>
#ifndef MUTANT
#define MUTANT 0
#endif

typedef int (*unary_fn)(int);

static int mc_inc(int x) { return (int)((unsigned)x + 1); }
static int mc_dbl(int x) { return (int)((unsigned)x * 2); }
__attribute__((noinline)) int mc_sq(int x) { return (int)((unsigned)x * (unsigned)x); }

static const unary_fn mc_ops[4] = {
    mc_inc,
#if MUTANT == 1
    mc_sq, mc_dbl,
#else
    mc_dbl, mc_sq,
#endif
    mc_inc};

int mc_fp_table(unsigned i, int x) { return mc_ops[i & 3](x); }

/* Calls the wrong one of two unknown callbacks. */
int mc_fp_target(unary_fn a, unary_fn b, int x) {
#if MUTANT == 2
    return b(x);
#else
    (void)b;
    return a(x);
#endif
}

void mc_fp_args(void (*cb)(int, int), int n) {
#if MUTANT == 3
    cb(1, n);
#else
    cb(n, 1);
#endif
}
