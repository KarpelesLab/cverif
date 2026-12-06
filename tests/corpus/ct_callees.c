/* Constant-time verification corpus (tests/ct.rs, `callees_*`): functions that are not marked
 * constant time, called out of line by functions that are, and given their secrets.  cverif
 * checks each as constant time for what its callers give it, and how it leaves memory.
 *
 *   ct_*    PROVED constant time: every function they give secrets to is constant time for them.
 *   leak_*  CT-VIOLATION, the violation of a callee (or of a call) as the reason.
 *   h_*     helpers, not marked; checked for their callers.
 *
 * With CALLEES_MUTANT defined (for cverif and the compiler alike) a second caller gives h_pat
 * a secret in its other parameter, for which h_pat is not constant time, and h_status returns
 * a value that depends on the secrets it is given. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

/* Kept out of line, and not specialised to a caller. */
#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

extern void ext_log(uint32_t x);
extern uint32_t ext_mix(uint32_t x);

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

uint32_t g_pub;
uint32_t g_out;

/* ---- one level ------------------------------------------------------------------------------ */

NI uint32_t h_mix(uint32_t a, uint32_t b)
{
    return (a ^ b) * 0x9e3779b9u + (a >> 3);
}

CT uint32_t ct_calls_mix(SECRET uint32_t k, uint32_t x)
{
    return h_mix(k, x) + 1;
}

NI uint32_t h_lookup(uint32_t i)
{
    return tbl[i & 15];
}

CT uint32_t leak_calls_lookup(SECRET uint32_t k)
{
    return h_lookup(k) ^ 1;
}

/* Constant time for a secret first parameter only. */
NI uint32_t h_pat(uint32_t a, uint32_t i)
{
    return a ^ tbl[i & 15];
}

CT uint32_t ct_pat_a(SECRET uint32_t a, uint32_t i)
{
    return h_pat(a, i) + 2;
}

#ifdef CALLEES_MUTANT
CT uint32_t leak_pat_i(uint32_t a, SECRET uint32_t i)
{
    return h_pat(a, i) + 3;
}
#endif

/* Secret memory behind a pointer. */
NI uint32_t h_sum(const uint32_t *p, size_t n)
{
    uint32_t s = 0;
    for (size_t i = 0; i < 4 && i < n; i++)
        s += p[i];
    return s;
}

CT uint32_t ct_sum(const uint32_t *SECRET k)
{
    return h_sum(k, 4) * 3;
}

NI uint32_t h_first_index(const uint32_t *p)
{
    return tbl[p[0] & 15];
}

CT uint32_t leak_first_index(const uint32_t *SECRET k)
{
    return h_first_index(k) + 1;
}

/* ---- chains ----------------------------------------------------------------------------------- */

NI uint32_t h_c2(uint32_t x)
{
    return x * 5 + 1;
}

NI uint32_t h_c1(uint32_t x)
{
    return h_c2(x ^ 7) + 3;
}

CT uint32_t ct_chain(SECRET uint32_t k)
{
    return h_c1(k) ^ 5;
}

NI uint32_t h_l2(uint32_t x)
{
    return tbl[x & 15];
}

NI uint32_t h_l1(uint32_t x)
{
    return h_l2(x + 1) + 3;
}

CT uint32_t leak_chain(SECRET uint32_t k)
{
    return h_l1(k) ^ 5;
}

/* ---- recursion -------------------------------------------------------------------------------- */

NI uint32_t h_rec(const uint32_t *p, uint32_t n)
{
    if (n == 0)
        return 0;
    return (p[0] * 3) ^ h_rec(p + 1, n - 1);
}

CT uint32_t ct_rec(const uint32_t *SECRET k)
{
    return h_rec(k, 3) + 1;
}

NI uint32_t h_rec_leak(const uint32_t *p, uint32_t n)
{
    if (n == 0)
        return 0;
    return tbl[p[0] & 15] ^ h_rec_leak(p + 1, n - 1);
}

CT uint32_t leak_rec(const uint32_t *SECRET k)
{
    return h_rec_leak(k, 3) + 1;
}

/* ---- functions whose code is not here ------------------------------------------------------- */

CT uint32_t leak_ext(SECRET uint32_t k)
{
    return ext_mix(k) + 1;
}

/* ---- memory ----------------------------------------------------------------------------------- */

/* A helper that stores nothing, then an external call given public values only. */
CT uint32_t ct_then_ext(SECRET uint32_t k, uint32_t x)
{
    uint32_t m = h_mix(k, x);
    ext_log(x);
    return m;
}

/* A helper that leaves the secret in a public object: an external call after it may read it. */
NI void h_store(uint32_t v)
{
    g_out = v;
}

CT void leak_store_then_ext(SECRET uint32_t k, uint32_t x)
{
    h_store(k);
    ext_log(x);
}

/* ... and a load from that object after the call is secret. */
CT uint32_t leak_store_then_index(SECRET uint32_t k)
{
    h_store(k);
    return tbl[g_out & 15];
}

/* A helper given a public pointer and a secret: what it stores there is secret afterwards. */
NI void h_put(uint32_t *p, uint32_t v)
{
    *p = v;
}

CT uint32_t leak_put_then_index(SECRET uint32_t k)
{
    h_put(&g_pub, k);
    return tbl[g_pub & 15];
}

/* The caller stores a secret in a public object; a helper reads it. */
NI uint32_t h_read(void)
{
    return g_pub * 3;
}

CT uint32_t ct_via_global(SECRET uint32_t k)
{
    g_pub = k;
    return h_read();
}

NI uint32_t h_read_index(void)
{
    return tbl[g_pub & 15];
}

CT uint32_t leak_via_global(SECRET uint32_t k)
{
    g_pub = k;
    return h_read_index();
}

/* The caller stores a secret in a public object, then calls a function whose code is not here. */
CT void leak_store_ext(SECRET uint32_t k)
{
    g_pub = k;
    ext_log(0);
}

/* A local object holding a secret, given to a helper. */
CT uint32_t leak_local_index(SECRET uint32_t k)
{
    uint32_t b[2] = {k, 0};
    return h_first_index(b);
}

CT uint32_t ct_local_sum(SECRET uint32_t k)
{
    uint32_t b[4] = {k, 1, 2, 3};
    return h_sum(b, 4);
}

/* ---- what a helper returns ------------------------------------------------------------------- */

/* A status that does not depend on the secrets the helper is given: the caller may index
 * with it, the claim resting on the helper's (with CALLEES_MUTANT it does depend on them). */
NI int h_status(const uint8_t *k, uint8_t *out, uint32_t n)
{
    out[0] = k[0] ^ 0x5a;
#ifdef CALLEES_MUTANT
    return (k[1] & 1) | (n > 4);
#else
    return n > 4;
#endif
}

CT uint32_t ct_status(const uint8_t *SECRET k, uint8_t *SECRET out, uint32_t n)
{
    return tbl[h_status(k, out, n) & 15];
}

/* A value that depends on the secrets, returned directly or through another helper. */
NI uint32_t h_ret_secret(const uint8_t *k)
{
    return k[0] & 3;
}

CT uint32_t leak_ret_index(const uint8_t *SECRET k)
{
    return tbl[h_ret_secret(k) & 15];
}

NI uint32_t h_ret_chain(const uint8_t *k, uint32_t n)
{
    return h_ret_secret(k) + n;
}

CT uint32_t leak_ret_chain(const uint8_t *SECRET k, uint32_t n)
{
    return tbl[h_ret_chain(k, n) & 15];
}
