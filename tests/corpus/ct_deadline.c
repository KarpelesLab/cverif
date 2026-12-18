/* Constant-time verification under a run deadline (tests/ct.rs, `run_deadline_*`): marked
 * functions, helpers they give secrets to, and application code that is neither.
 *
 *   ct_*    marked, PROVED constant time.
 *   leak_*  marked, CT-VIOLATION through its helper.
 *   h_*     helpers, not marked: checked for the secrets their callers give them.
 *   app_*   not marked and given no secret: verified after all of the above. */
#include <stdint.h>
#include "cverif.h"

/* Kept out of line, and not specialised to a caller. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

NI uint32_t h_fold(uint32_t a, uint32_t b)
{
    return (a ^ b) * 0x9e3779b9u + (a >> 3);
}

NI uint32_t h_index(uint32_t i)
{
    return tbl[i & 15];
}

/* The smallest function of the file: a tail call, as memzero is one to explicit_bzero. */
CT uint32_t ct_fold(SECRET uint32_t k, uint32_t x)
{
    return h_fold(k, x);
}

CT uint32_t leak_index(SECRET uint32_t k)
{
    return h_index(k) ^ 1;
}

uint32_t app_next(uint32_t x)
{
    return x + 1;
}

/* Calls a helper with public values only. */
uint32_t app_mix(uint32_t x, uint32_t y)
{
    return h_fold(x, y) + h_fold(y, 7) + 3;
}

uint32_t app_sum(const uint32_t *p)
{
    uint32_t s = 0;
    for (uint32_t i = 0; i < 4; i++)
        s += p[i] ^ (s << 1);
    return s;
}
