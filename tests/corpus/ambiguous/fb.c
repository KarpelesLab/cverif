/* Second copy of `foo` in the image.  MUTANT 2: not the same function. */
#ifndef MUTANT
#define MUTANT 0
#endif
int foo_b(int x) {
#if MUTANT == 2
    return x * 3 + 2;
#else
    return x * 3 + 1;
#endif
}

/* `scale` as a compiler specialises it for callers that pass 5: the second argument is
   not read. */
int scale_b(int x, int k) {
    (void)k;
    return (x + 1) * 5;
}

#include <stdarg.h>
int vsum_b(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    while (n-- > 0)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

/* A function the model cannot read (a computed goto). */
int cg_b(int x) {
    void *t = x ? &&one : &&two;
    goto *t;
one:
    return 1;
two:
    return 2;
}
