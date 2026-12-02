/* Variadic function definitions.  Under the AAPCS a variadic function always uses the base
 * standard: the variable arguments continue the argument word sequence (the rest of r0-r3,
 * then the stack), a va_list is a pointer into that sequence (the callee pushes the remaining
 * argument registers just below the stacked arguments), arguments of 8-byte alignment start
 * at an even word, and every argument takes a whole number of words.  Each MUTANT value
 * changes exactly one function; built with -DMUTANT=n and verified against the unmodified
 * source, that function must be a mismatch. */
#include <stdarg.h>
#include <stddef.h>
#ifndef MUTANT
#define MUTANT 0
#endif

int vsnprintf(char *buf, size_t n, const char *fmt, va_list ap);
void uart_write(const char *s, int n);
int ext_vlog(int level, const char *fmt, va_list ap);
int ext_printf(const char *fmt, ...);

int va_sum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    for (int i = 0; i < (n & 7); i++)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

/* Mutant 1: one argument too many. */
int va_min(int a, ...) {
    va_list ap;
    va_start(ap, a);
    int b = va_arg(ap, int);
#if MUTANT == 1
    (void)va_arg(ap, int);
#endif
    int c = va_arg(ap, int);
    va_end(ap);
    int m = a < b ? a : b;
    return m < c ? m : c;
}

/* Mutant 2: a 64-bit argument read without its 8-byte alignment. */
long long va_sum_ll(int n, ...) {
    va_list ap;
    va_start(ap, n);
#if MUTANT == 2
    unsigned lo = va_arg(ap, unsigned);
    unsigned hi = va_arg(ap, unsigned);
    long long a = (long long)((unsigned long long)hi << 32 | lo);
#else
    long long a = va_arg(ap, long long);
#endif
    long long b = va_arg(ap, long long);
    va_end(ap);
    return a + b + n;
}

long long va_mixed(int a, int b, int c, ...) {
    va_list ap;
    va_start(ap, c);
    int x = va_arg(ap, int);
    long long y = va_arg(ap, long long);
    int z = va_arg(ap, int);
    va_end(ap);
    return (y ^ x) + z + (a - b);
}

const char *va_nth_str(int n, ...) {
    va_list ap;
    va_start(ap, n);
    const char *s = va_arg(ap, const char *);
    if (n)
        s = va_arg(ap, const char *);
    va_end(ap);
    return s;
}

double va_dsum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double a = va_arg(ap, double);
    double b = va_arg(ap, double);
    va_end(ap);
    return a + b;
}

struct pt {
    int x, y;
};
struct big {
    int a, b, c, d, e;
};
struct w8 {
    long long v;
    int tag;
};
struct odd {
    char c[6];
};

int va_pt(int n, ...) {
    va_list ap;
    va_start(ap, n);
    struct pt p = va_arg(ap, struct pt);
    va_end(ap);
    return p.x * 3 + p.y + n;
}

int va_big(int n, ...) {
    va_list ap;
    va_start(ap, n);
    struct big b = va_arg(ap, struct big);
    va_end(ap);
    return b.a + b.e + n;
}

/* Mutant 3: a structure that needs 8-byte alignment read from the next word. */
int va_w8(int n, ...) {
    va_list ap;
    va_start(ap, n);
#if MUTANT == 3
    struct pt q = va_arg(ap, struct pt);
    int t = va_arg(ap, int);
    struct w8 w = { (long long)((unsigned long long)(unsigned)q.y << 32 | (unsigned)q.x), t };
#else
    struct w8 w = va_arg(ap, struct w8);
#endif
    int k = va_arg(ap, int);
    va_end(ap);
    return (int)(w.v >> 3) + w.tag + k;
}

/* Mutant 4: a structure taken as one word too many. */
int va_odd(int n, ...) {
    va_list ap;
    va_start(ap, n);
    struct odd o = va_arg(ap, struct odd);
#if MUTANT == 4
    (void)va_arg(ap, int);
#endif
    int k = va_arg(ap, int);
    va_end(ap);
    return o.c[0] + o.c[5] + k + n;
}

/* A log wrapper: the va_list escapes to the library as a pointer to the saved arguments. */
int va_log(char *buf, size_t n, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = vsnprintf(buf, n, fmt, ap);
    va_end(ap);
    if (r > 0)
        uart_write(buf, r);
    return r;
}

/* Mutant 5: the va_list passed on after one argument was consumed. */
int va_level(int level, const char *fmt, ...) {
    va_list ap;
    int r;
    if (level < 2)
        return 0;
    va_start(ap, fmt);
#if MUTANT == 5
    (void)va_arg(ap, int);
#endif
    r = ext_vlog(level, fmt, ap);
    va_end(ap);
    return r;
}

/* Mutant 6: va_copy ignored, the second read continues the first list. */
unsigned va_copy_twice(unsigned a, ...) {
    va_list ap, aq;
    va_start(ap, a);
    va_copy(aq, ap);
    unsigned x = va_arg(ap, unsigned);
#if MUTANT == 6
    unsigned y = va_arg(ap, unsigned);
#else
    unsigned y = va_arg(aq, unsigned);
#endif
    va_end(aq);
    va_end(ap);
    return x * 2 + y + a;
}

/* The va_list copied, then both escape to the library. */
int va_two_lists(const char *fmt, ...) {
    va_list ap, aq;
    va_start(ap, fmt);
    va_copy(aq, ap);
    int r = ext_vlog(1, fmt, ap);
    r += ext_vlog(2, fmt, aq);
    va_end(aq);
    va_end(ap);
    return r;
}

int va_vsum(int n, va_list ap) {
    int s = 0;
    for (int i = 0; i < (n & 3); i++)
        s += va_arg(ap, int);
    return s;
}

int va_sum_via(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = va_vsum(n, ap);
    va_end(ap);
    return s;
}

int va_many(int a, int b, int c, int d, ...) {
    va_list ap;
    va_start(ap, d);
    int e = va_arg(ap, int);
    int f = va_arg(ap, int);
    va_end(ap);
    return a + b + c + d + e + f;
}

/* A 64-bit named argument leaves r1 unused: the variable arguments start in r2. */
int va_after_ll(long long x, ...) {
    va_list ap;
    va_start(ap, x);
    int a = va_arg(ap, int);
    long long b = va_arg(ap, long long);
    va_end(ap);
    return (int)(x >> 1) + a + (int)(b >> 32);
}

int va_narrow(int n, ...) {
    va_list ap;
    va_start(ap, n);
    char c = (char)va_arg(ap, int);
    short s = (short)va_arg(ap, int);
    va_end(ap);
    return c + s;
}

/* A va_list received from the caller, by value and by address. */
long long va_take_ll(va_list ap) { return va_arg(ap, long long) + va_arg(ap, int); }
int va_take_w8(va_list ap) {
    struct w8 w = va_arg(ap, struct w8);
    return (int)w.v + w.tag;
}
int va_take_pt(va_list *ap) {
    struct pt p = va_arg(*ap, struct pt);
    return p.x - p.y;
}
int va_take_int(va_list *ap) { return va_arg(*ap, int); }
int va_fwd(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int r = va_take_pt(&ap);
    r += va_take_int(&ap);
    va_end(ap);
    return r;
}

/* A structure result is returned through memory: its address comes first, in r0. */
struct tri {
    int a, b, c;
};
struct tri va_make_tri(int a, ...) {
    va_list ap;
    va_start(ap, a);
    struct tri t = { a, va_arg(ap, int), 0 };
    t.c = va_arg(ap, int);
    va_end(ap);
    return t;
}

/* The list traversed twice. */
int va_restart(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int a = va_arg(ap, int);
    va_end(ap);
    va_start(ap, n);
    int b = va_arg(ap, int);
    void *p = va_arg(ap, void *);
    va_end(ap);
    return a - b + (p != 0);
}

/* Calls of variadic functions: defined here, and external. */
int va_call_ll(int a) { return (int)va_sum_ll(a, 1LL, (long long)a); }
int va_call_pt(int a, int b) {
    struct pt p = { a, b };
    return va_pt(1, p);
}
int va_call_w8(long long v, int t) {
    struct w8 w = { v, t };
    return va_w8(0, w, 5);
}
int va_call_odd(char x) {
    struct odd o = { { x, 1, 2, 3, 4, 5 } };
    return va_odd(2, o, 9);
}
/* The padding word before `b` and the bytes after the structure are unspecified, but the
 * saved arguments escape to the library. */
int va_call_log(int a, long long b) { return va_level(3, "%d %lld", a, b); }
int va_call_log_odd(char x) {
    struct odd o = { { x, 1, 2, 3, 4, 5 } };
    return va_level(4, "%p", o, x);
}
int va_call_ext(int a, long long b, double d) { return ext_printf("%d %lld %f", a, b, d); }
int va_call_float(float f) { return ext_printf("%f", f); }
