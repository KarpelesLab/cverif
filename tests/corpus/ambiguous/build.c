/* The program as built.  What the image calls `foo` is two functions here, `foo_a` and
   `foo_b`: the symbol table the test hands over names both `foo` (and both `scale_*`
   `scale`), which is what the source under verification (app.c) calls. */
#ifndef MUTANT
#define MUTANT 0
#endif
int foo_a(int), foo_b(int), other(int), bar(int);
int scale_a(int, int), scale_b(int, int);
int vsum_a(int, ...), vsum_b(int, ...);

__attribute__((noinline)) int other(int x) { return x * 5; }

int some_fn(int x) {
    int a = foo_a(x);
    a += bar(a);
#if MUTANT == 1
    return a + other(a); /* not an address named foo */
#else
    return a + foo_b(a);
#endif
}

int only_a(int x) { return foo_a(x) + 1; }
int only_b(int x) { return foo_b(x) + 2; }

/* Each call reaches the code that fits its constant. */
int scaled(int x, int y) {
#if MUTANT == 3
    return scale_b(x, 3) + scale_a(y, 5); /* the clone for 5, called for 3 */
#else
    return scale_a(x, 3) + scale_b(y, 5);
#endif
}

typedef int (*fn)(int);
fn get_a(void) { return foo_a; }
fn get_b(void) { return foo_b; }
int through(int x) {
    fn f = foo_b;
    return bar(x) + f(x);
}

int sums(int x, int y) { return vsum_a(2, x, y) + vsum_b(1, y); }
int sum_a(int x) { return vsum_a(1, x); }

int cg_a(int), cg_b(int);
int jumps(int x) { return cg_a(x) + cg_b(x + 1); }
