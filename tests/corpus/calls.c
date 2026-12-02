/* Internal helpers (inlined or not) and calls to functions defined elsewhere. */

extern int ext1(int);
extern void ext_void(void);
extern int ext6(int, int, int, int, int, int);
extern long long ext64(long long a, int b);
extern void ext_abort(void) __attribute__((noreturn));

int g_state;

static int helper(int x) { return x * 3 + 1; }
static __attribute__((noinline)) unsigned mix(unsigned x, unsigned y) { return (x ^ (y << 3)) + (x >> 2); }

int call_helper(int x) { return helper(x & 0xff) + helper((x >> 8) & 0xff); }
unsigned call_mix(unsigned a) { return mix(a, 3) + mix(a, 5); }
int call_ext(int x) { return ext1(x ^ 1) * 2; }
int call_ext_twice(int x) {
    int a = ext1(x);
    int b = ext1(a);
    return a ^ b;
}
void call_void(void) {
    ext_void();
    ext_void();
}
int tail_call(int x) { return ext1(x ^ 5); }
int cond_call(int x) {
    if (x > 0)
        return ext1(x);
    return 0;
}
int many_args(int a) { return ext6(a, 2, 3, 4, 5, 6); }
long long call64(long long a) { return ext64(a ^ 1, 7) ^ 1; }
int call_with_global(int x) {
    g_state = x;
    int r = ext1(x);
    return r ^ g_state;
}
int store_then_call(int *p, int x) {
    *p = x;
    return ext1(*p);
}
unsigned fact(unsigned n) { return n <= 1 ? 1 : n * fact(n - 1); }
unsigned fact5(void) { return fact(5); }
