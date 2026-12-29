/* Constant-time verification corpus (tests/ct_ahead_memory.rs, issue #267): one check made
 * ahead of its round, and nothing else in progress beside the check its round waits for.
 *
 *   ct_deep  gives its secret to b_first, which gives it to b_second.
 *   ct_slow  gives its secret to h_slow, which gives it to s_after.
 *
 * The first round checks b_first and h_slow.  While the check of h_slow is in progress, the
 * second round is foreseen as far as the first tells: it checks b_second, for a secret in
 * its first parameter, and that check is made ahead.  What s_after is given depends on
 * h_slow, so nothing is made ahead of it. */
#include <stdint.h>
#include "cverif.h"

/* Kept out of line, and not specialised to a caller. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI uint32_t b_second(uint32_t x, uint32_t y)
{
    return ((x + y) << 3) ^ (x >> 5);
}

NI uint32_t b_first(uint32_t x)
{
    return b_second(x, 9) - 2;
}

CT uint32_t ct_deep(SECRET uint32_t k)
{
    return b_first(k) + 4;
}

NI uint32_t s_after(uint32_t x)
{
    return x * 7 + 1;
}

NI uint32_t h_slow(uint32_t x)
{
    return s_after(x ^ 0x55) + 3;
}

CT uint32_t ct_slow(SECRET uint32_t k)
{
    return h_slow(k) - 1;
}
