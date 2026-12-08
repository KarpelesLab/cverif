/* Constant-time verification corpus (tests/ct.rs, `all_violations_*`, issue #104): every
 * violation of a claim is reported, not only the first.  A first violation that the user
 * takes as harmless (a branch on what is really a public round count, a callee's false
 * alarm) no longer hides the real leak that follows it.
 *
 *   leak_branch_then_load  a branch on a secret, then a load from a table indexed by a
 *                          secret (the shape of Gladman AES: the round count, then the
 *                          T-tables): both reported, the branch first.
 *   leak_same_load         one load indexed by a secret, reached on both arms of a public
 *                          branch: reported once.
 *   leak_loop_load         one load indexed by a secret in every iteration of a loop:
 *                          reported once.
 *   leak_callee_then_div   a callee that branches on what it is given, then a division of a
 *                          secret: both reported (the division the verdict's).
 *   leak_two_callees       two callees given secrets that are not constant time: both
 *                          reported.
 *   ct_table               constant time: no violation.
 *   h_*                    helpers, not marked; checked for their callers. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t sbox[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

CT void leak_branch_then_load(SECRET uint32_t rounds, SECRET uint32_t k, uint8_t *out)
{
    if (rounds == 10) {
        out[1] = 7;
    }
    out[0] = sbox[k & 15];
}

CT void leak_same_load(SECRET uint32_t k, uint32_t p, uint8_t *out)
{
    if (p) {
        out[1] = 3;
    }
    out[0] = sbox[k & 15];
}

CT void leak_loop_load(SECRET uint32_t k, uint8_t *out, uint32_t n)
{
    for (uint32_t i = 0; i < n; i++) {
        out[i] = sbox[(k + i) & 15];
    }
}

NI uint32_t h_branchy(uint32_t v, uint8_t *note)
{
    if (v & 1) {
        note[0] = 1;
    }
    return v + 1;
}

NI uint32_t h_divide(uint32_t v, uint32_t d)
{
    return v / d;
}

CT uint32_t leak_callee_then_div(SECRET uint32_t k, uint32_t d, uint8_t *note)
{
    uint32_t a = h_branchy(k, note);
    return a + k / d;
}

CT uint32_t leak_two_callees(SECRET uint32_t k, uint32_t d, uint8_t *note)
{
    uint32_t a = h_branchy(k ^ 0x55, note);
    return a + h_divide(k, d);
}

CT uint32_t ct_table(SECRET uint32_t k, uint32_t i)
{
    return sbox[i & 15] ^ k;
}
