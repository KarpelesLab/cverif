/* Mutants for the language features of cfeatures.c.  Each MUTANT value changes the behaviour
 * of exactly one function; the binary is verified against the unmodified source. */
#include <stdint.h>
#ifndef MUTANT
#define MUTANT 0
#endif

typedef int (*unary_fn)(int);

static int mc_inc(int x) { return (int)((unsigned)x + 1); }
static int mc_dbl(int x) { return (int)((unsigned)x * 2); }
__attribute__((noinline)) int mc_sq(int x) { return (int)((unsigned)x * (unsigned)x); }

static const unary_fn mc_ops[4] = {
    mc_inc,
#if MUTANT == 1
    mc_sq, mc_dbl,
#else
    mc_dbl, mc_sq,
#endif
    mc_inc};

int mc_fp_table(unsigned i, int x) { return mc_ops[i & 3](x); }

/* Calls the wrong one of two unknown callbacks. */
int mc_fp_target(unary_fn a, unary_fn b, int x) {
#if MUTANT == 2
    return b(x);
#else
    (void)b;
    return a(x);
#endif
}

void mc_fp_args(void (*cb)(int, int), int n) {
#if MUTANT == 3
    cb(1, n);
#else
    cb(n, 1);
#endif
}

/* ---- structures by value ---- */

struct mpt {
    int x, y;
};
struct mbig {
    int v[5];
};

struct mpt mc_sv_ret(int a, int b) {
#if MUTANT == 4
    struct mpt p = {b, a};
#else
    struct mpt p = {a, b};
#endif
    return p;
}

int mc_sv_stack(int a, int b, int c, struct mpt p) {
#if MUTANT == 5
    return (a & b) ^ (c | p.y) ^ p.y;
#else
    return (a & b) ^ (c | p.x) ^ p.y;
#endif
}

struct mbig mc_sv_big(int x) {
    struct mbig b;
    for (int i = 0; i < 5; i++)
        b.v[i] = x ^ i;
#if MUTANT == 6
    b.v[3] = x;
#endif
    return b;
}

/* ---- bit-fields ---- */

struct mflags {
    unsigned ready : 1;
    unsigned mode : 3;
    unsigned count : 12;
    int delta : 5;
    unsigned char tag : 4;
};

struct mflags mc_flags = {1, 5,
#if MUTANT == 14
                          1001,
#else
                          1000,
#endif
                          -3, 9};

void mc_bf_set(struct mflags *f, unsigned m) {
#if MUTANT == 7
    f->count = m & 7;
#else
    f->mode = m;
#endif
}

int mc_bf_signed(const struct mflags *f) {
#if MUTANT == 8
    return (unsigned)f->delta & 31;
#else
    return f->delta;
#endif
}

unsigned mc_bf_global(void) { return mc_flags.count; }

/* ---- switch ranges ---- */

/* (Not callable through `unary_fn`: a mutant here must not affect mc_fp_target.) */
unsigned mc_range(int c) {
    switch (c) {
#if MUTANT == 9
    case '0' ... '8':
#else
    case '0' ... '9':
#endif
        return c - '0';
    default:
        return 99;
    }
}

/* ---- volatile ---- */

#define MREG(a) (*(volatile uint32_t *)(a))
extern void mc_ext(void);

uint32_t mc_vol_twice(void) {
#if MUTANT == 10
    return MREG(0x40000004) * 2;
#else
    return MREG(0x40000004) + MREG(0x40000004);
#endif
}

void mc_vol_dup(void) {
    MREG(0x40000008) = 1;
#if MUTANT != 11
    MREG(0x40000008) = 1;
#endif
}

void mc_vol_order(void) {
#if MUTANT == 12
    mc_ext();
    MREG(0x40000030) = 1;
#else
    MREG(0x40000030) = 1;
    mc_ext();
#endif
    MREG(0x40000030) = 2;
}

void mc_vol_value(uint32_t v) {
#if MUTANT == 13
    MREG(0x40000040) = v + 1;
#else
    MREG(0x40000040) = v;
#endif
}

uint32_t mc_vol_extra(void) {
    uint32_t v = MREG(0x40000050);
#if MUTANT == 15
    (void)MREG(0x40000050); /* reading a device register twice is observable */
#endif
    return v;
}
