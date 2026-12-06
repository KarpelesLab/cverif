/* Constant-time verification corpus (tests/ct.rs, `fatal_and_stores_*`): helpers that store
 * secrets only into memory their callers already treat as secret, public globals read after
 * such a call, and error paths into a handler that does not return (`ensure` ->
 * `fatal_error`, as in vendor firmware).
 *
 *   ct_*    PROVED constant time (ct_checked*: for the runs that do not end in fatal_error).
 *   leak_*  CT-VIOLATION.
 *   h_*     helpers, not marked; checked for their callers. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

extern void ext_show(const char *msg, uint32_t x);
extern void ext_log(uint32_t x);

typedef struct {
    uint32_t v[4];
} bn;

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

/* Public globals: the clock, a number of rounds. */
uint32_t SystemCoreClock = 16000000;
uint32_t g_rounds = 4;

/* The fatal error handler: shows the message, reads the clock, never returns. */
NI __attribute__((noreturn)) void fatal_error(const char *msg, int line)
{
    ext_show(msg, SystemCoreClock + (uint32_t)line);
    for (;;) {
    }
}

#define ensure(c, msg)                     \
    do {                                   \
        if (!(c))                          \
            fatal_error(msg, __LINE__);    \
    } while (0)

/* ---- stores through a pointer whose memory is secret ---------------------------------------- */

/* r += a (mod 2^128): stores values that depend on the secrets through r. */
NI void h_add(bn *r, const bn *a)
{
    uint32_t c = 0;
    for (int i = 0; i < 4; i++) {
        uint64_t t = (uint64_t)r->v[i] + a->v[i] + c;
        r->v[i] = (uint32_t)t;
        c = (uint32_t)(t >> 32);
    }
}

/* A hash of x over a public number of rounds (the loop bound is a public global). */
NI uint32_t h_rounds(const bn *x)
{
    uint32_t h = 0;
    for (uint32_t i = 0; i < g_rounds; i++)
        h = h * 31u + x->v[i & 3];
    return h;
}

/* t gets the secret sum; memory the function treats as public is unchanged, so the rounds
 * stay public. */
CT uint32_t ct_after_store(bn *SECRET k, bn *SECRET t)
{
    h_add(t, k);
    return h_rounds(t);
}

/* The secret sum goes to memory the function treats as public (pub is not secret), and is
 * then used as an index: a leak. */
CT uint32_t leak_store_then_index(bn *SECRET k, bn *pub)
{
    h_add(pub, k);
    return tbl[pub->v[0] & 15];
}

/* ---- error paths ---------------------------------------------------------------------------- */

/* A branch on the secrets into the fatal error handler: the runs that return take the same
 * time.  The handler's reading of the clock and its calls do not count. */
CT uint32_t ct_checked(const uint8_t *SECRET key)
{
    uint32_t d = 0;
    for (int i = 0; i < 4; i++)
        d |= key[i];
    ensure(d != 0, "zero key");
    return d * 3u;
}

/* The same check before a store to a secret buffer and a call. */
CT void ct_checked_add(bn *SECRET k, bn *SECRET t)
{
    ensure((k->v[0] | k->v[1]) != 0, "zero");
    h_add(t, k);
}

/* A branch on a secret byte that does not end in the handler. */
CT uint32_t leak_branch_key(const uint8_t *SECRET key)
{
    if (key[0] & 1)
        ext_log(5);
    return 9;
}

/* A secret-indexed table lookup. */
CT uint32_t leak_index_key(const uint8_t *SECRET key)
{
    return tbl[key[1] & 15];
}

/* Before failing, the arm logs a secret: observable, not only the failure. */
CT uint32_t leak_log_then_fail(const uint8_t *SECRET key)
{
    uint32_t d = key[0] ^ key[1];
    if (d == 0) {
        ext_log(d + 1);
        fatal_error("equal", __LINE__);
    }
    return d;
}

/* A handler that returns is no failure: the branch on the secret is a leak. */
NI void soft_error(const char *msg, int line)
{
    ext_show(msg, (uint32_t)line);
}

CT uint32_t leak_soft_check(const uint8_t *SECRET key)
{
    uint32_t d = key[2];
    if (d == 0)
        soft_error("zero", __LINE__);
    return d + 1;
}

/* ---- stores through a pointer to a local object, or to a parameter's memory ----------------- */

/* The secret sum goes to a local object: memory the function treats as public is unchanged. */
CT uint32_t ct_store_local(const bn *SECRET k)
{
    bn t = {{0}};
    h_add(&t, k);
    return tbl[g_rounds & 15] + t.v[1];
}

/* ... and the local object is secret. */
CT uint32_t leak_store_local_index(const bn *SECRET k)
{
    bn t = {{0}};
    h_add(&t, k);
    return tbl[t.v[0] & 15];
}

/* The secret sum goes to the caller's output: a store of its own there. */
CT void ct_store_param(const bn *SECRET k, bn *out)
{
    h_add(out, k);
}

/* Which its caller gives a local object. */
CT uint32_t ct_store_chain(const bn *SECRET k)
{
    bn t = {{0}};
    ct_store_param(k, &t);
    return tbl[g_rounds & 15] + t.v[2];
}

/* After a store of secrets behind out, another pointer may alias it. */
CT uint32_t leak_store_param_alias(const bn *SECRET k, bn *out, const uint32_t *pub)
{
    h_add(out, k);
    return tbl[*pub & 15];
}
