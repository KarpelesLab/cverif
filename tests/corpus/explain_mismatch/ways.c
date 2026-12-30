/* The ways a difference reaches the report (issue #278): every function here is compiled
 * with -DBINARY and verified against this text read without it, so that each differs from
 * its source in the one place marked, and `--explain` has a difference to show for it.
 * `tests/explain_mismatch.rs` says which way each is. */
typedef unsigned int size_t;
void *memcpy(void *restrict, const void *restrict, size_t);

#ifdef BINARY
#define K 3
#else
#define K 2
#endif

/* A difference on a path, in a function that calls nothing. */
unsigned plain(unsigned x)
{
    if (x > 10)
        return x * K;
    return x + 1;
}

/* A difference next to a call of a library function whose code is not in the input (the
 * reported way: the function is read again with the call given the library's meaning, and
 * the difference found by that reading is the one reported). */
unsigned char pool[128];
unsigned take(const unsigned char *src, unsigned n)
{
    if (n > 64)
        return 0;
    memcpy(pool, src, 64);
    return pool[1] + n * K;
}

/* A difference that the library's meaning of the call takes away: what the source reads
 * back after the copy is what was copied only if `memcpy` copies. */
unsigned relies(const unsigned char *src, unsigned n)
{
    if (n > 64)
        return 0;
    memcpy(pool, src, 64);
#ifdef BINARY
    return src[1] + n;
#else
    return pool[1] + n;
#endif
}

/* A difference inside a callee the binary has inline: the source follows it. */
static inline unsigned scaled(unsigned x) { return x * K + 1; }
unsigned follows(unsigned x)
{
    if (x > 5)
        return scaled(x) ^ 0x55;
    return 0;
}

/* A difference in a callee with code of its own: its caller is compared with the call
 * (modular) or follows it (--no-modular). */
__attribute__((noinline)) unsigned leaf(unsigned x) { return x + K; }
unsigned caller(unsigned x)
{
    if (x & 1)
        return leaf(x) * 2;
    return x;
}

/* A difference of calls: the binary makes the two in the other order. */
void first(unsigned);
void second(unsigned);
unsigned sequence(unsigned x)
{
    if (x > 100)
        return 1;
#ifdef BINARY
    second(x);
    first(x);
#else
    first(x);
    second(x);
#endif
    return 0;
}

/* A difference whatever the order in which the two operands are evaluated. */
unsigned one(void);
unsigned two(void);
unsigned orders(unsigned x)
{
    if (x == 7)
        return 0;
    return one() - two() + K;
}

/* A proof that holds only where signed overflow is undefined: with -fwrapv the source
 * gives 0 for the largest int, and the binary 1. */
int wraps(int x) { return x + 1 > x; }

/* Proofs that hold for one reading only of what the image does not record: whether the
 * unit was optimised, and whether it is hosted. */
unsigned by_option(unsigned x)
{
#ifdef __OPTIMIZE__
    return x + 5;
#else
    return x + 6;
#endif
}
unsigned by_hosting(unsigned x)
{
#if __STDC_HOSTED__
    return x + 9;
#else
    return x + 8;
#endif
}

#ifdef FP
/* A difference under every plan of contraction: the sum of a product, which the compiler
 * may fuse (-ffp-contract), subtracted where the source adds. */
float fused(float a, float b, float c)
{
#ifdef BINARY
    return a * b - c;
#else
    return a * b + c;
#endif
}
#endif

/* A function without a difference, and one whose loop has no bound a path can reach. */
unsigned same(unsigned x) { return x ^ 0x1234; }
unsigned spins(const unsigned char *p, unsigned n)
{
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++)
        s = s * 31 + p[i];
    return s;
}
