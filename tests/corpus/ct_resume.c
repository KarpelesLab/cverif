/* Checks of callees that a run under `--timeout` makes in several rounds
 * (tests/time_limit_wait.rs): marked functions whose secret goes down a chain of helpers,
 * so that a helper is only known to be given the secret once the check of the one before it
 * was made, one round later.
 *
 *   leak_deep   marked: its secret reaches a table lookup three calls down (r_top, r_mid,
 *               r_leaf): CT-VIOLATION, found by the check of r_leaf, in the third round.
 *   ct_deep     marked, PROVED constant time through c_top, c_mid, c_leaf.
 *   leak_own    marked, CT-VIOLATION in its own code.
 *   leak_gives  marked: gives its secret to leak_own, and to g_leaf, which is constant time.
 *   app_*       not marked and given no secret. */
#include <stdint.h>
#include "cverif.h"

/* Kept out of line, and not specialised to a caller. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

NI uint32_t r_leaf(uint32_t x, uint32_t s)
{
    return tbl[s & 15] + x;
}

NI uint32_t r_mid(uint32_t x, uint32_t s)
{
    return r_leaf(x ^ 3, s) + 1;
}

NI uint32_t r_top(uint32_t x, uint32_t s)
{
    return r_mid(x + 7, s) ^ 5;
}

CT uint32_t leak_deep(uint32_t x, SECRET uint32_t k)
{
    return r_top(x, k) * 3;
}

NI uint32_t c_leaf(uint32_t a, uint32_t s)
{
    return (a ^ s) * 0x9e3779b9u + (s >> 3);
}

NI uint32_t c_mid(uint32_t a, uint32_t s)
{
    return c_leaf(a + 1, s) ^ a;
}

NI uint32_t c_top(uint32_t a, uint32_t s)
{
    return c_mid(a ^ 9, s) + a;
}

CT uint32_t ct_deep(SECRET uint32_t k, uint32_t x)
{
    return c_top(x, k) + 2;
}

NI CT uint32_t leak_own(SECRET uint32_t k)
{
    return tbl[k & 15];
}

NI uint32_t g_leaf(uint32_t a, uint32_t s)
{
    return (a + s) * 0x85ebca6bu ^ (s >> 5);
}

CT uint32_t leak_gives(SECRET uint32_t k, uint32_t x)
{
    return leak_own(k) + g_leaf(x, k);
}

uint32_t app_next(uint32_t x)
{
    return x + 1;
}

/* Calls a helper with public values only. */
uint32_t app_mix(uint32_t x, uint32_t y)
{
    return c_leaf(x, y) + c_leaf(y, 7) + 3;
}

uint32_t app_sum(const uint32_t *p)
{
    uint32_t s = 0;
    for (uint32_t i = 0; i < 4; i++)
        s += p[i] ^ (s << 1);
    return s;
}
