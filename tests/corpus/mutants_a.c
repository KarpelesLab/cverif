/* Arithmetic mutants: each MUTANT value changes exactly one function in the way a
 * miscompilation of the corresponding idiom would. */
#ifndef MUTANT
#define MUTANT 0
#endif

typedef unsigned long long u64;
typedef long long s64;

/* wrong reciprocal: the result differs only for a few large inputs */
unsigned a_div10(unsigned x) {
#if MUTANT == 1
    return (unsigned)(((u64)x * 0xCCCCCCCCull) >> 35);
#else
    return x / 10;
#endif
}

/* shift off by one after the multiply */
unsigned a_div7(unsigned x) {
#if MUTANT == 2
    return x / 14;
#else
    return x / 7;
#endif
}

/* rounding towards minus infinity instead of zero for negative dividends */
int a_sdiv8(int x) {
#if MUTANT == 3
    return x >> 3;
#else
    return x / 8;
#endif
}

int a_sdiv10(int x) {
#if MUTANT == 4
    return x < 0 ? (x - 9) / 10 : x / 10;
#else
    return x / 10;
#endif
}

/* missing carry into the high word */
u64 a_add64(u64 a, u64 b) {
#if MUTANT == 5
    return ((u64)((unsigned)(a >> 32) + (unsigned)(b >> 32)) << 32) | (unsigned)((unsigned)a + (unsigned)b);
#else
    return a + b;
#endif
}

/* swapped operands of a subtraction */
int a_sub(int a, int b) {
#if MUTANT == 6
    return (int)((unsigned)b - (unsigned)a);
#else
    return (int)((unsigned)a - (unsigned)b);
#endif
}

/* signed instead of unsigned comparison */
int a_below(unsigned a, unsigned b) {
#if MUTANT == 7
    return (int)a < (int)b;
#else
    return a < b;
#endif
}

/* remainder test with the wrong bound */
int a_divisible3(unsigned x) {
#if MUTANT == 8
    return x * 0xAAAAAAABu <= 0x55555556u;
#else
    return x % 3 == 0;
#endif
}

/* high half of a signed product taken as unsigned */
int a_mulhi(int a, int b) {
#if MUTANT == 9
    return (int)(((u64)(unsigned)a * (unsigned)b) >> 32);
#else
    return (int)(((s64)a * b) >> 32);
#endif
}

/* rotate by the wrong amount */
unsigned a_rotl5(unsigned x) {
#if MUTANT == 10
    return (x << 5) | (x >> 26);
#else
    return (x << 5) | (x >> 27);
#endif
}

/* 64-bit comparison that ignores the low words */
int a_lt64(s64 a, s64 b) {
#if MUTANT == 11
    return (int)(a >> 32) < (int)(b >> 32);
#else
    return a < b;
#endif
}

/* saturation at the wrong limit */
int a_clamp(int x) {
#if MUTANT == 12
    return x < 0 ? 0 : x > 256 ? 255 : x;
#else
    return x < 0 ? 0 : x > 255 ? 255 : x;
#endif
}

/* modulo of a negative number computed as if unsigned */
int a_smod7(int x) {
#if MUTANT == 13
    return (int)((unsigned)x % 7);
#else
    return x % 7;
#endif
}

/* pointer difference scaled by the wrong element size */
struct a_s12 {
    int c[3];
};
int a_ptrdiff(struct a_s12 *a, struct a_s12 *b) {
#if MUTANT == 14
    return (int)(((char *)a - (char *)b) / 16);
#else
    return a - b;
#endif
}

/* count-leading-zeros off by one */
int a_clz(unsigned x) {
#if MUTANT == 15
    return x ? __builtin_clz(x >> 1) : 32;
#else
    return x ? __builtin_clz(x) : 32;
#endif
}

/* multiplication by a nearby constant */
unsigned a_mul100(unsigned x) {
#if MUTANT == 16
    return (x << 6) + (x << 5) + (x << 3);
#else
    return x * 100;
#endif
}

/* a quarter of a small sum taken with the wrong shift (the bound of the sum makes the
   source's division and the machine's shift the same term) */
unsigned a_quarter(unsigned x) {
    unsigned n = (x & 31) + 1;
#if MUTANT == 17
    return n + n / 8;
#else
    return n + n / 4;
#endif
}
