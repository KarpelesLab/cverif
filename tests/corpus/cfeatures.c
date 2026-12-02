/* Language features beyond plain integer code: function pointers, structures by value,
 * bit-fields, wide and ranged switches, volatile device registers. */
#include <stdint.h>

/* ---- calls through function pointers ---- */

extern int fp_ext(int);

static int fp_inc(int x) { return (int)((unsigned)x + 1); }
static int fp_dbl(int x) { return (int)((unsigned)x * 2); }
static int fp_neg(int x) { return (int)(0u - (unsigned)x); }
__attribute__((noinline)) int fp_sq(int x) { return (int)((unsigned)x * (unsigned)x); }

typedef int (*unary_fn)(int);

static const unary_fn fp_ops[4] = {fp_inc, fp_dbl, fp_neg, fp_sq};

int fp_table(unsigned i, int x) { return fp_ops[i & 3](x); }

int fp_select(int which, int x) {
    unary_fn f = which ? fp_inc : fp_sq;
    return f(x) + 1;
}

int fp_restricted(unary_fn p, int x) { return p == fp_sq ? p(x) : fp_dbl(x); }

/* An arbitrary pointer: the call itself is the observable effect. */
int fp_param(unary_fn p, int x) { return p(x ^ 3) + 1; }

/* Read from a global: any code may be installed there. */
int (*fp_hook)(unsigned);
int fp_global(unsigned x, int fallback) {
    if (fp_hook)
        return fp_hook(x);
    return fallback;
}

void fp_callback(void (*cb)(int, int), int n) {
    cb(n, 1);
    cb(n, 2);
}

int fp_extern_addr(int x) {
    unary_fn f = fp_ext;
    return f(x) + 2;
}
