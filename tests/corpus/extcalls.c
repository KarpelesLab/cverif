/* External calls: out-parameters and buffers on the stack, runtime helpers,
 * argument passing corner cases, string literals. */
#include <stdint.h>
#include <string.h>

struct pt {
    int x, y;
};
struct rec {
    char tag;
    int value;
    short extra;
};
struct holder {
    int *p;
    int n;
};

extern void ext_get(int *out);
extern int ext_use(const struct pt *p);
extern void ext_fill(char *buf, unsigned n);
extern int ext_rec(struct rec *r);
extern void ext_hold(struct holder *h);
extern int ext2(int *a, int *b);
extern int ext1(int);
extern void ext_void(void);
extern int ext8(int a, long long b, int c, long long d, int e);
extern int ext_mixed(long long a, int b, int c, int d, long long e, char f);
extern long long ext_ll(int);
extern _Bool ext_bool(int);
extern signed char ext_schar(int);
extern unsigned short ext_ushort(int);
extern short ext_short(int);
extern void ext_die(int) __attribute__((noreturn));
extern int ext_printf(const char *fmt, ...);
extern int ext_puts(const char *s);

/* ---- addresses of locals ---- */

int out_param(void) {
    int v;
    ext_get(&v);
    return v + 1;
}

int out_param_init(int x) {
    int v = x * 2;
    ext_get(&v);
    return v ^ x;
}

int struct_in(int a, int b) {
    struct pt tmp = {a, b + 1};
    return ext_use(&tmp);
}

int buffer_out(void) {
    char buf[16];
    ext_fill(buf, sizeof buf);
    return buf[0] + buf[15];
}

int buffer_inout(int x) {
    char buf[8];
    buf[0] = (char)x;
    buf[1] = 'a';
    ext_fill(buf, 2);
    return buf[1];
}

int padded_rec(int v) {
    struct rec r;
    r.tag = 't';
    r.value = v;
    r.extra = 3;
    int k = ext_rec(&r);
    return k + r.value + r.extra;
}

int twice(int x) {
    int v = x;
    ext_get(&v);
    v += 3;
    ext_get(&v);
    return v;
}

int two_locals(int x) {
    int a = x, b = x + 1;
    int r = ext2(&a, &b);
    return r + a - b;
}

int same_local_twice(int x) {
    int a = x;
    return ext2(&a, &a) + a;
}

int nested_pointer(int x) {
    int v = x;
    struct holder h = {&v, 1};
    ext_hold(&h);
    return v + h.n;
}

int kept_across_other_call(int x) {
    int v = x;
    int w = x + 7;
    ext_get(&v);
    /* v stays reachable by the callee; w is private and must survive. */
    ext_void();
    return v + w;
}

int cond_escape(int x) {
    int v = 5;
    if (x > 0)
        ext_get(&v);
    return v;
}

static int helper_out(int *p) {
    ext_get(p);
    return *p + 1;
}
int via_helper(void) {
    int v;
    return helper_out(&v);
}

int param_addr(int x) {
    ext_get(&x);
    return x;
}

extern int ext_sum(const int *a, int n);

int idx_ptr(unsigned i) {
    char buf[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    ext_fill(&buf[i & 3], 2);
    return buf[5];
}

int loop_escape(int n) {
    int v = 0;
    for (int i = 0; i < 3; i++) {
        ext_get(&v);
        v += n;
    }
    return v;
}

int arr_sum(int x) {
    int a[5] = {x, 2, 3};
    return ext_sum(a, 5);
}

int big_buf(void) {
    char buf[64];
    memset(buf, 0, sizeof buf);
    buf[3] = 'x';
    ext_fill(buf, 64);
    return buf[63];
}

int two_scopes(int x) {
    int a = x;
    ext_get(&a);
    {
        int b = a + 1;
        ext_get(&b);
        a += b;
    }
    return a;
}

struct big {
    int w[6];
};
int big_struct(int x) {
    struct big b = {{x, x + 1}};
    struct big c = b;
    c.w[5] = 9;
    return ext_sum(c.w, 6) + ext_sum(b.w, 2);
}

/* ---- structures returned through memory ---- */

struct triple {
    int a, b, c;
};
extern struct triple ext_triple(int seed);
extern struct triple ext_triple2(int seed, long long wide);

int ret_struct(int x) {
    struct triple t = ext_triple(x);
    return t.a + t.b * 2 + t.c;
}

int ret_struct_twice(int x) {
    struct triple t = ext_triple(x);
    struct triple u = ext_triple(t.a);
    t.b += 1;
    ext_void();
    return t.b + u.c;
}

int ret_struct_member(int x) { return ext_triple2(x, 5).b; }

/* ---- runtime helpers ---- */

unsigned long long udiv64(unsigned long long a, unsigned long long b) { return a / b; }
long long sdiv64(long long a, long long b) { return a / b; }
unsigned long long umod64(unsigned long long a, unsigned long long b) { return a % b; }
long long smod64(long long a, long long b) { return a % b; }
unsigned udivmod(unsigned a, unsigned b) { return a / b + a % b; }
int sdivmod(int a, int b) { return a / b - a % b; }
unsigned long long shl64(unsigned long long a, unsigned n) { return a << (n & 63); }
unsigned long long shr64(unsigned long long a, unsigned n) { return a >> (n & 63); }
long long sar64(long long a, unsigned n) { return a >> (n & 63); }
unsigned long long mul64(unsigned long long a, unsigned long long b) { return a * b; }
int cmp64(long long a, long long b) { return a < b ? -1 : a > b; }
int ucmp64(unsigned long long a, unsigned long long b) { return a < b ? -1 : a > b; }
unsigned var_udiv(unsigned a, unsigned b) { return a / b; }
int var_sdiv(int a, int b) { return a / b; }
unsigned var_umod(unsigned a, unsigned b) { return a % b; }
int var_smod(int a, int b) { return a % b; }
int clz32(unsigned x) { return x ? __builtin_clz(x) : 32; }

/* ---- argument passing ---- */

int many_mixed(int a, long long b) { return ext8(a, b, a + 1, b + 1, 5); }
int mixed2(long long a, int b) { return ext_mixed(a, b, 3, 4, a ^ 5, (char)b); }
long long ret_ll(int x) { return ext_ll(x) + 1; }
int ret_bool(int x) { return ext_bool(x) ? 10 : 20; }
int ret_schar(int x) { return ext_schar(x) + 1; }
int ret_ushort(int x) { return ext_ushort(x) + 1; }
int ret_short(int x) { return ext_short(x) * 2; }
int die_if_neg(int x) {
    if (x < 0)
        ext_die(x);
    return x + 1;
}
void always_die(int x) { ext_die(x + 1); }

/* ---- strings ---- */

int print_fmt(int x) { return ext_printf("%d %s\n", x, "str"); }
int print_two(int x) {
    ext_puts("hello");
    return ext_printf("hello %d\n", x);
}
int print_shared(void) { return ext_puts("lo") + ext_puts("hello"); }
int len_const(void) { return (int)strlen("hello, world"); }
int cmp_const(void) { return strcmp("abc", "abd") < 0; }
int memcmp_const(void) { return memcmp("abcd", "abce", 4) < 0 ? 1 : 2; }
unsigned len_var(const char *s) { return strlen(s); }
/* The __builtin_ forms are folded by the compiler even in freestanding mode. */
int len_folded(void) { return (int)__builtin_strlen("hello, world"); }
int cmp_folded(void) { return __builtin_strcmp("abc", "abd") < 0; }
int cmp_folded_eq(void) { return __builtin_strcmp("same", "same"); }
int memcmp_folded(int x) { return __builtin_memcmp("abcd", "abce", 4) > 0 ? x : x + 2; }
int cmp_sign(void) { return strcmp("zeta", "alpha") > 0 ? 7 : 9; }
