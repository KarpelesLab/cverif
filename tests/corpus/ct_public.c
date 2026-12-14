/* Constant-time verification corpus (tests/ct.rs, `declared_public_*`): memory declared
 * PUBLIC (cverif.h) where the analysis would otherwise take it as secret: a member of a
 * structure behind a secret pointer (a hash's length), an object read after a call that may
 * have left secrets anywhere (a clock), the memory a pointer parameter points to (a curve's
 * constants) when a helper is checked with all of memory secret, what a pointer loaded from
 * a member or an object points to; and what a helper returns, public given those.
 *
 *   ct_*    PROVED constant time, assuming what is declared public (with -DNO_PUBLIC, where
 *           nothing is: CT-VIOLATION, except ct_plain_*).
 *   leak_*  CT-VIOLATION either way (except leak_store_count, leak_local_count and
 *           leak_store_info, which store into memory only the declarations make public).
 *   h_*     helpers, not marked; checked for their callers. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

#ifdef NO_PUBLIC
#undef PUBLIC
#define PUBLIC
#endif

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

/* ---- a member: the length of a hash ------------------------------------------------------- */

typedef struct {
    uint32_t state[4];
    PUBLIC uint32_t count;
    uint8_t buf[16];
} hctx;

NI void h_compress(uint32_t *st, const uint8_t *blk)
{
    for (int i = 0; i < 4; i++)
        st[i] ^= blk[i];
}

/* The position in the buffer comes from the count: a public store address, a public branch. */
CT uint32_t ct_final(hctx *SECRET c, uint8_t *out)
{
    uint32_t used = c->count & 15;
    c->buf[used] = 0x80;
    if (used > 11)
        h_compress(c->state, c->buf);
    out[0] = (uint8_t)c->state[0];
    return used;
}

/* The count grows by a public length. */
CT void ct_update(hctx *SECRET c, uint32_t len)
{
    c->count += len;
    if ((c->count & 15) == 0)
        h_compress(c->state, c->buf);
}

/* A secret stored into the count, declared public. */
CT void leak_store_count(hctx *SECRET c)
{
    c->count = c->state[1];
}

/* A branch on the state: not declared public. */
CT uint32_t leak_branch_state(hctx *SECRET c)
{
    if (c->state[2] & 1)
        return 3;
    return c->count;
}

/* A local context: its count stays public after a call that updates it. */
NI void h_update(hctx *c, const uint8_t *m)
{
    c->state[0] ^= m[0];
    c->count += 1;
}

CT uint32_t ct_local_ctx(const uint8_t *SECRET m)
{
    hctx c = {{0}, 0, {0}};
    h_update(&c, m);
    return tbl[c.count & 15];
}

/* A secret put into the count of a local context. */
CT uint32_t leak_local_count(const uint8_t *SECRET m)
{
    hctx c = {{0}, 0, {0}};
    c.count = m[1];
    h_update(&c, m);
    return c.state[0];
}

/* ---- an object read after a call that may have left secrets in memory ---------------------- */

uint32_t g_sink;
PUBLIC uint32_t g_clock = 16000000;

/* The caller knows the address that holds the secret. */
NI void h_sink(const uint8_t *k)
{
    g_sink = k[0];
}

CT uint32_t ct_clock_after_call(const uint8_t *SECRET k)
{
    h_sink(k);
    return tbl[g_clock & 15];
}

/* An unknown destination may overlap the clock. Now the caller needs
 * the declaration, even when the callee is checked. */
uint32_t *g_dest = &g_sink;

NI void h_unknown(const uint8_t *k)
{
    *g_dest = k[0];
}

CT uint32_t ct_clock_after_unknown(const uint8_t *SECRET k)
{
    h_unknown(k);
    return tbl[g_clock & 15];
}

/* The object the secret went to. */
CT uint32_t leak_sink_after_call(const uint8_t *SECRET k)
{
    h_sink(k);
    return tbl[g_sink & 15];
}

/* ---- the memory a pointer parameter points to ---------------------------------------------- */

typedef struct {
    uint32_t p[4];
    uint32_t a;
} curve_t;

const curve_t curve = {{1, 2, 3, 4}, 0};

/* Checked with all of memory secret (its callers leave secrets in memory): the curve is not. */
NI uint32_t h_curve(const curve_t *PUBLIC cv, const uint32_t *x)
{
    if (cv->a)
        return x[0] + cv->p[1];
    return x[1] ^ cv->p[2];
}

CT uint32_t ct_curve(const uint32_t *SECRET x)
{
    h_sink((const uint8_t *)x);
    return h_curve(&curve, x);
}

/* Secret memory given for the parameter declared public. */
CT uint32_t leak_curve_secret(const uint32_t *SECRET x)
{
    return h_curve((const curve_t *)x, x);
}

/* ---- nothing declared ----------------------------------------------------------------------- */

CT uint32_t ct_plain_xor(const uint32_t *SECRET x)
{
    return x[0] ^ x[1];
}

/* ---- data behind a pointer loaded from memory ------------------------------------------------ */

typedef struct {
    const curve_t *PUBLIC curve; /* what it points to */
    uint32_t n;
} info_t;

/* Checked with all of memory secret: the curve the info points to is not. */
NI uint32_t h_info(const info_t *PUBLIC inf, const uint32_t *x)
{
    if (inf->curve->a)
        return x[0] + inf->curve->p[1];
    return x[1] ^ inf->curve->p[2];
}

CT uint32_t ct_info(const uint32_t *SECRET x, const info_t *inf)
{
    h_sink((const uint8_t *)x);
    return h_info(inf, x);
}

/* A secret stored where the curve pointer points. */
CT void leak_store_info(const uint32_t *SECRET x, const info_t *inf)
{
    ((curve_t *)inf->curve)->p[0] = x[0];
}

/* A pointer object, and what it points to. */
PUBLIC const curve_t *PUBLIC g_curve = &curve;

CT uint32_t ct_global_curve(const uint32_t *SECRET x)
{
    h_sink((const uint8_t *)x);
    return tbl[g_curve->p[3] & 15] ^ x[0];
}

/* ---- what a helper returns ------------------------------------------------------------------ */

/* Compares public bytes (an algorithm tag) in memory that may hold secrets: what it returns
 * is public, given what is declared. */
NI int h_memcmp_var(const void *PUBLIC s1, const void *PUBLIC s2, size_t n)
{
    const uint8_t *a = s1, *b = s2;
    for (size_t i = 0; i < n; i++)
        if (a[i] != b[i])
            return a[i] - b[i];
    return 0;
}

static const uint8_t tag[4] = {'B', 'I', 'P', '3'};

CT uint32_t ct_algo_tag(const uint8_t *SECRET k, const uint8_t *algo)
{
    h_sink(k);
    return tbl[h_memcmp_var(algo, tag, 4) & 15] ^ k[1];
}

/* A helper storing a secret through a pointer to memory its caller declares public. */
NI void h_put(uint32_t *d, const uint8_t *k)
{
    d[0] = k[0];
}

CT uint32_t leak_put_public(const uint8_t *SECRET k, uint32_t *PUBLIC d)
{
    h_put(d, k);
    return tbl[d[0] & 15];
}
