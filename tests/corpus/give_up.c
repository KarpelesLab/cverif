/* For tests/give_up.rs: functions whose verification sets something aside on its thread
 * while it runs (a reading of the build that the image does not record, what its attempts
 * found), next to plain ones.  Whichever of them is given up, the others are verified as
 * if it had not been. */
#include <stdint.h>

/* Proved as built only where signed overflow is undefined: the comparison is folded. */
int over(int x)
{
    return x + 1 > x;
}

int over_scaled(int x)
{
    return (x * 2) / 2;
}

/* Proved as built only where accesses through incompatible types do not meet: the value
 * stored first is returned without being read again. */
int alias_float(int *i, float *f)
{
    *i = 1;
    *f = 2.0f;
    return *i;
}

int alias_short(int *a, short *b)
{
    *a = 5;
    *b = 7;
    return *a + 1;
}

/* Both at once. */
int alias_over(int *a, short *b, int x)
{
    *a = x;
    *b = 7;
    return *a + 1 > x;
}

/* A loop: proved by induction. */
uint32_t sum(const uint32_t *p, unsigned n)
{
    uint32_t s = 0;
    for (unsigned i = 0; i < n; i++)
        s += p[i];
    return s;
}

unsigned count_bits(uint32_t v)
{
    unsigned n = 0;
    while (v) {
        v &= v - 1;
        n++;
    }
    return n;
}

/* An internal function and its callers. */
static __attribute__((noinline)) int helper(int a, int b)
{
    return a * 3 + (b ^ 5);
}

int calls(int a)
{
    return helper(a, 0) + helper(a + 1, 2);
}

int calls_twice(int a, int b)
{
    return helper(calls(a), b) - helper(b, a);
}

/* Plain arithmetic and branches. */
unsigned mix(unsigned a, unsigned b)
{
    return (a ^ b) * 2654435761u + (a >> 3);
}

int clamp(int v, int lo, int hi)
{
    if (v < lo)
        return lo;
    if (v > hi)
        return hi;
    return v;
}

uint32_t select(uint32_t which, uint32_t a, uint32_t b, uint32_t c)
{
    switch (which & 3) {
    case 0:
        return a + b;
    case 1:
        return a - c;
    case 2:
        return (b << 3) | (c >> 29);
    default:
        return a ^ b ^ c;
    }
}

uint64_t wide(uint64_t a, uint32_t b)
{
    return a * b + (a >> 7);
}
