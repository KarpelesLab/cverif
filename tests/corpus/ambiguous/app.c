/* The program as its source has it: one `foo`, one `scale`. */
#ifndef MUTANT
#define MUTANT 0
#endif
int bar(int);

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
