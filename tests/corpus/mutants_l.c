/* Loop mutants.  Each MUTANT value changes the behaviour of exactly one function; the tests
 * compile with -DMUTANT=n and verify against the unmodified source.  Mutants 1-12 differ within
 * the first few iterations and must be reported; mutants 20 and up only differ after many
 * iterations, beyond what path exploration reaches: they must never be proved. */
#include <stdint.h>
#ifndef MUTANT
#define MUTANT 0
#endif

extern int ext_step(int);

#define STATUS (*(volatile uint32_t *)0x40001000)
#define DATA (*(volatile uint32_t *)0x40001004)

/* 1: off-by-one bound */
unsigned ml_sum_bytes(const unsigned char *p, unsigned n) {
    unsigned s = 0;
#if MUTANT == 1
    for (unsigned i = 0; i <= n; i++)
#else
    for (unsigned i = 0; i < n; i++)
#endif
        s += p[i];
    return s;
}

/* 2: wrong step */
unsigned ml_sum_n(unsigned n) {
    unsigned s = 0;
#if MUTANT == 2
    for (unsigned i = 0; i < n; i += 2)
#else
    for (unsigned i = 0; i < n; i++)
#endif
        s += i ^ (s >> 3);
    return s;
}

/* 3: wrong accumulator update */
int ml_xor_ints(const int *p, int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
#if MUTANT == 3
        s += p[i];
#else
        s ^= p[i];
#endif
    return s;
}

/* 4: stores swapped */
void ml_split(unsigned char *lo, unsigned char *hi, const uint16_t *src, unsigned n) {
    for (unsigned i = 0; i < n; i++) {
#if MUTANT == 4
        hi[i] = (unsigned char)src[i];
        lo[i] = (unsigned char)(src[i] >> 8);
#else
        lo[i] = (unsigned char)src[i];
        hi[i] = (unsigned char)(src[i] >> 8);
#endif
    }
}

/* 5: final iteration missing */
void ml_fill(unsigned char *p, unsigned n, unsigned char v) {
#if MUTANT == 5
    for (unsigned i = 0; i + 1 < n; i++)
#else
    for (unsigned i = 0; i < n; i++)
#endif
        p[i] = v;
}

/* 6: exit condition changed */
unsigned ml_gcd(unsigned a, unsigned b) {
#if MUTANT == 6
    while (b > 1) {
#else
    while (b) {
#endif
        unsigned t = a % b;
        a = b;
        b = t;
    }
    return a;
}

/* 7: early exit returns the wrong index */
int ml_find(const unsigned char *p, unsigned n, unsigned char x) {
    for (unsigned i = 0; i < n; i++)
        if (p[i] == x)
#if MUTANT == 7
            return (int)i + 1;
#else
            return (int)i;
#endif
    return -1;
}

/* 8: argument of the call in the loop */
int ml_call_each(int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
#if MUTANT == 8
        s += ext_step(i + 1);
#else
        s += ext_step(i);
#endif
    return s;
}

/* 9: polls a different bit */
void ml_send(const uint8_t *p, unsigned n) {
    for (unsigned i = 0; i < n; i++) {
#if MUTANT == 9
        while (!(STATUS & 4))
#else
        while (!(STATUS & 2))
#endif
            ;
        DATA = p[i];
    }
}

/* 10: result after the loop */
unsigned ml_strlen(const char *s) {
    unsigned n = 0;
    while (s[n])
        n++;
#if MUTANT == 10
    return n + 1;
#else
    return n;
#endif
}

/* 11: copy direction of the pointers */
void ml_copy(unsigned char *dst, const unsigned char *src, unsigned n) {
    while (n--)
#if MUTANT == 11
        *dst++ = *src;
#else
        *dst++ = *src++;
#endif
}

/* 12: do-while divisor */
unsigned ml_digits(unsigned x) {
    unsigned n = 0;
    do {
        n++;
#if MUTANT == 12
        x /= 8;
#else
        x /= 10;
#endif
    } while (x);
    return n;
}

/* 20: one iteration far into the loop differs */
unsigned ml_deep_sum(const unsigned char *p, unsigned n) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++) {
#if MUTANT == 20
        if (i == 1000)
            s += 1;
#endif
        s += p[i];
    }
    return s;
}

/* 21: one store far into the loop differs */
void ml_deep_fill(unsigned char *p, unsigned n, unsigned char v) {
    for (unsigned i = 0; i < n; i++)
#if MUTANT == 21
        p[i] = i == 300 ? (unsigned char)(v ^ 1) : v;
#else
        p[i] = v;
#endif
}

/* 22: the loop stops early, but only for long inputs */
unsigned ml_deep_strlen(const char *s) {
    unsigned n = 0;
#if MUTANT == 22
    while (s[n] && n < 500)
#else
    while (s[n])
#endif
        n++;
    return n;
}

/* 23: a call in the loop gets a different argument on a late iteration */
int ml_deep_calls(int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
#if MUTANT == 23
        s += ext_step(i == 200 ? 0 : i);
#else
        s += ext_step(i);
#endif
    return s;
}

/* 24: the scalar result differs only when the count is large */
unsigned ml_deep_count(unsigned x) {
    unsigned steps = 0;
    while (x > 1) {
        x >>= 1;
        steps++;
#if MUTANT == 24
        if (steps == 30)
            steps = 29;
#endif
    }
    return steps;
}

/* 25: an inner loop that differs from its third round on, in late rounds of the outer loop:
   a path of the outer loop's induction that stops at its third arrival at the inner loop,
   before the inner loop has a cut point, is not a path explored to its end */
unsigned ml_deep_nested(const unsigned char *const *rows, unsigned n) {
    unsigned s = 0;
    for (unsigned i = 0; i < n; i++) {
        const unsigned char *r = rows[i];
        for (unsigned j = 0; r[j] != 0; j++)
#if MUTANT == 25
            s += i >= 100 && j >= 2 ? r[j] + 1u : r[j];
#else
            s += r[j];
#endif
    }
    return s;
}
