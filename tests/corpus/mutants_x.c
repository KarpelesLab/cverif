/* Mutants for external calls: each MUTANT value changes exactly one function.
 * Compiled with -DMUTANT=n and verified against the unmodified source. */
#include <string.h>
#ifndef MUTANT
#define MUTANT 0
#endif

struct holder {
    int *p;
    int n;
};

extern void ext_get(int *out);
extern int ext2(int *a, int *b);
extern void ext_fill(char *buf, unsigned n);
extern void ext_hold(struct holder *h);
extern int ext8(int a, long long b, int c, long long d, int e);
extern int ext_printf(const char *fmt, ...);

/* The value the callee stored must be the one used afterwards. */
int x_out(int x) {
    int v = x;
#if MUTANT == 1
    int old = v;
    ext_get(&v);
    return old + 1;
#else
    ext_get(&v);
    return v + 1;
#endif
}

/* Which local is passed where. */
int x_which(int x) {
    int a = x, b = x + 1;
#if MUTANT == 2
    return ext2(&b, &a);
#else
    return ext2(&a, &b);
#endif
}

/* Contents of a buffer handed to the callee. */
int x_buf(int x) {
    char buf[8];
    buf[0] = (char)x;
#if MUTANT == 3
    buf[1] = 'b';
#else
    buf[1] = 'a';
#endif
    ext_fill(buf, 2);
    return buf[0];
}

/* A local reachable only through another local. */
int x_nested(int x) {
    int v = x;
#if MUTANT == 4
    int w = x;
    struct holder h = {&w, 1};
    ext_hold(&h);
    return v + w;
#else
    struct holder h = {&v, 1};
    ext_hold(&h);
    return v + v;
#endif
}

unsigned long long x_div64(unsigned long long a, unsigned long long b) {
#if MUTANT == 5
    return a % b;
#else
    return a / b;
#endif
}

int x_str(int x) {
#if MUTANT == 6
    return ext_printf("value %d\n", x, "hellp");
#else
    return ext_printf("value %d\n", x, "hello");
#endif
}

/* An argument passed on the stack. */
int x_stackarg(int a, long long b) {
#if MUTANT == 7
    return ext8(a, b, a + 1, b + 2, 5);
#else
    return ext8(a, b, a + 1, b + 1, 5);
#endif
}

int x_strlen(void) {
#if MUTANT == 8
    return (int)__builtin_strlen("hell");
#else
    return (int)__builtin_strlen("hello");
#endif
}

long long x_shift64(long long a, unsigned n) {
#if MUTANT == 9
    return (long long)((unsigned long long)a >> (n & 63));
#else
    return a >> (n & 63);
#endif
}

/* The callee can still reach v at the second call: its value must be current. */
int x_stale_store(int x) {
    int v = x;
    ext_get(&v);
#if MUTANT == 10
    int r = v;
    extern void ext_void(void);
    ext_void();
    v = r + 1;
    return v;
#else
    v = v + 1;
    extern void ext_void(void);
    ext_void();
    return v;
#endif
}
