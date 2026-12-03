/* The program as its source has it: one `foo`, one `scale`. */
#ifndef MUTANT
#define MUTANT 0
#endif
int bar(int);
#include <stdarg.h>

#ifdef FOO_ELSEWHERE
int foo(int x);
#else
int foo(int x) { return x * 3 + 1; }
#endif

int scale(int x, int k) { return (x + 1) * k; }

int other(int x) { return x * 5; }

int some_fn(int x) {
    int a = foo(x);
    a += bar(a);
    return a + foo(a);
}

int only_a(int x) { return foo(x) + 1; }
int only_b(int x) { return foo(x) + 2; }

int scaled(int x, int y) { return scale(x, 3) + scale(y, 5); }

typedef int (*fn)(int);
fn get_a(void) { return foo; }
fn get_b(void) { return foo; }
int through(int x) {
    fn f = foo;
    return bar(x) + f(x);
}

int vsum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    while (n-- > 0)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

int sums(int x, int y) { return vsum(2, x, y) + vsum(1, y); }
int sum_a(int x) { return vsum(1, x); }

int cg(int x) {
    void *t = x ? &&one : &&two;
    goto *t;
one:
    return 1;
two:
    return 2;
}

int jumps(int x) { return cg(x) + cg(x + 1); }
