/* Constant-time verification corpus (tests/ct_rounds.rs, issue #267): the checks of the
 * functions that constant-time functions give secrets to are made in rounds, and a check
 * starts before its round where what it will be given can be told.  Four marked functions,
 * each at the top of a chain of helpers kept out of line; a helper is checked for the
 * secrets its caller's check finds it is given, so a chain is checked one helper a round,
 * and what a helper's check finds (its value depends on the secret) is taken up by its
 * caller's next check, one caller a round.
 *
 *   leak_deep  gives its secret to a_first, which gives it to a_second, which gives it to
 *              a_third, which gives it to a_index: a table index.  CT-VIOLATION, for a
 *              load three calls below it, known in the fourth round only.
 *   ct_deep    the same depth, constant time all the way down: b_first, b_second, b_third.
 *   ct_join    c_first gives c_join a secret in its first parameter.
 *   ct_slow    h_slow gives s_after its secret, and c_join one in its second parameter: what
 *              c_join is checked for depends on the check of h_slow, and nothing of the
 *              first two chains does.
 *
 * With JOIN_LEAKS defined (for cverif and the compiler alike), c_join is not constant time
 * for a secret in its second parameter: only the check of h_slow gives it one.  It is
 * checked for what its callers give it together, so it is then a violation of both chains
 * (c_join, c_first, ct_join, h_slow, ct_slow), found once h_slow is checked. */
#include <stdint.h>
#include "cverif.h"

/* Kept out of line, and not specialised to a caller. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

/* ---- the secret reaches a table index three calls down ------------------------------------ */

NI uint32_t a_index(uint32_t i)
{
    return tbl[i & 15];
}

NI uint32_t a_third(uint32_t x)
{
    return a_index(x >> 4) + 1;
}

NI uint32_t a_second(uint32_t x, uint32_t y)
{
    return a_third(x ^ y) * 3;
}

NI uint32_t a_first(uint32_t x)
{
    return a_second(x, 5) + 7;
}

CT uint32_t leak_deep(SECRET uint32_t k)
{
    return a_first(k) ^ 1;
}

/* ---- the same depth, constant time ---------------------------------------------------------- */

NI uint32_t b_third(uint32_t x)
{
    return (x << 3) ^ (x >> 5);
}

NI uint32_t b_second(uint32_t x, uint32_t y)
{
    return b_third(x + y) * 5;
}

NI uint32_t b_first(uint32_t x)
{
    return b_second(x, 9) - 2;
}

CT uint32_t ct_deep(SECRET uint32_t k)
{
    return b_first(k) + 4;
}

/* ---- a helper two chains give secrets to ---------------------------------------------------- */

NI uint32_t c_join(uint32_t a, uint32_t b)
{
#ifdef JOIN_LEAKS
    return a + tbl[b & 15];
#else
    return a + (b ^ 0x33);
#endif
}

NI uint32_t c_first(uint32_t x)
{
    return c_join(x, 1) + 2;
}

CT uint32_t ct_join(SECRET uint32_t k)
{
    return c_first(k) * 9;
}

/* ---- the check the others do not wait for --------------------------------------------------- */

NI uint32_t s_after(uint32_t x)
{
    return x * 7 + 1;
}

NI uint32_t h_slow(uint32_t x)
{
    return s_after(x ^ 0x55) + c_join(1, x);
}

CT uint32_t ct_slow(SECRET uint32_t k)
{
    return h_slow(k) - 1;
}

/* Neither a callee nor a caller of any other function. */
uint32_t independent(uint32_t x)
{
    return x + 5;
}
