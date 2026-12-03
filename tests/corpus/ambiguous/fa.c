/* First copy of `foo` in the image (the symbol table of the test calls it `foo`). */
int foo_a(int x) { return x * 3 + 1; }

/* `scale` as compiled for callers that pass 3. */
int scale_a(int x, int k) { return (x + 1) * k; }

/* A function the model does not execute (it takes variable arguments): no trial can tell
   whether an address is it. */
#include <stdarg.h>
int vsum_a(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    while (n-- > 0)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

/* A function the model cannot read (a computed goto). */
int cg_a(int x) {
    void *t = x ? &&one : &&two;
    goto *t;
one:
    return 1;
two:
    return 2;
}
