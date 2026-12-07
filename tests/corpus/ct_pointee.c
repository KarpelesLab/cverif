/* Constant-time verification corpus (tests/ct.rs, `pointee_*`, issue #74): helpers given a
 * public pointer into memory where their caller stored secrets next to public bytes, as
 * trezor-crypto's `hmac_sha256_Init` gives `sha256_Init` and `sha256_Update` the hash context
 * inside its HMAC context, after storing the padded key beside it and into a static buffer.
 * Checked for their callers, the helpers find secret only the bytes their callers hold as
 * secret: a public pointer is a public value, and the bytes it points to that the caller
 * knows to be public (stored before an earlier call included) stay public.
 *
 *   ct_*    PROVED constant time.
 *   leak_*  CT-VIOLATION: a helper branches on, or computes an address from, a secret byte
 *           its caller stored behind the pointer (before the call, or before an earlier call
 *           that leaves it there).  leak_loop: the caller itself computes an address from
 *           such a byte in a later iteration of a loop (BOUNDED, or CT-VIOLATION).
 *   h_*     helpers, not marked; checked for their callers.  Each leak has helpers of its own:
 *           a helper is checked once for all its callers together. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

typedef struct {
    uint32_t state[8];
    uint64_t bitcount;
    uint8_t buffer[64];
} hctx_inner;

typedef struct {
    uint8_t o_key_pad[64];
    hctx_inner ctx;
} hctx_outer;

static const uint32_t iv[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                               0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

/* The padded key, as KeepKey's `static CONFIDENTIAL uint8_t i_key_pad[]`. */
static uint8_t ipad[64];

/* sha256_Init: public stores only. */
#define INIT(name)                                         \
    NI void name(hctx_inner *c)                            \
    {                                                      \
        for (int i = 0; i < 8; i++) {                      \
            c->state[i] = iv[i];                           \
        }                                                  \
        for (int i = 0; i < 64; i++) {                     \
            c->buffer[i] = 0;                              \
        }                                                  \
        c->bitcount = 0;                                   \
    }

/* sha256_Update: branches on the count of bytes already hashed. */
#define UPDATE(name)                                                \
    NI void name(hctx_inner *c, const uint8_t *d, size_t len)       \
    {                                                               \
        uint32_t used = (uint32_t)(c->bitcount >> 3) & 63;          \
        if (used != 0) {                                            \
            c->buffer[used] ^= d[0];                                \
        }                                                           \
        for (size_t i = 0; i < 64; i++) {                           \
            c->buffer[i] ^= d[i];                                   \
        }                                                           \
        c->bitcount += (uint64_t)len << 3;                          \
    }

/* sha256_Final: the padding goes where the count says. */
#define FINAL(name)                                                 \
    NI void name(hctx_inner *c, uint8_t *out)                       \
    {                                                               \
        uint32_t used = (uint32_t)(c->bitcount >> 3) & 63;          \
        c->buffer[used] = 0x80;                                     \
        for (int i = 0; i < 8; i++) {                               \
            out[i] = (uint8_t)c->state[i];                          \
        }                                                           \
    }

/* A lookup indexed by a word of the buffer. */
#define PEEK(name, at)                                              \
    NI uint32_t name(const hctx_inner *c)                           \
    {                                                               \
        return tbl[c->buffer[at] & 15];                             \
    }

/* A helper that leaves the count alone. */
#define TOUCH(name)                                                 \
    NI void name(hctx_inner *c)                                     \
    {                                                               \
        c->state[0] = 1;                                            \
    }

INIT(h_init)
UPDATE(h_update)
FINAL(h_final)
PEEK(h_peek0, 0)

/* hmac_sha256_Init: the padded key into the outer context and into a static buffer, then
 * the hash context beside it initialised and updated. */
CT void ct_hinit(hctx_outer *h, const uint8_t *SECRET key)
{
    for (int i = 0; i < 64; i++) {
        h->o_key_pad[i] = key[i] ^ 0x5c;
        ipad[i] = key[i] ^ 0x36;
    }
    h_init(&h->ctx);
    h_update(&h->ctx, ipad, 64);
}

/* After the key is stored, the count and a buffer byte other than the one looked up are
 * public. */
CT uint32_t ct_final(hctx_outer *h, const uint8_t *SECRET key, uint8_t *out)
{
    for (int i = 0; i < 64; i++) {
        h->o_key_pad[i] = key[i] ^ 0x5c;
    }
    h_init(&h->ctx);
    h->ctx.buffer[9] = key[1];
    h_final(&h->ctx, out);
    return h_peek0(&h->ctx);
}

INIT(h_init_a)
UPDATE(h_update_a)

/* The count is secret at the call: h_update_a branches on it. */
CT void leak_count(hctx_outer *h, const uint8_t *SECRET key)
{
    h_init_a(&h->ctx);
    h->ctx.bitcount = key[0];
    h_update_a(&h->ctx, ipad, 64);
}

TOUCH(h_touch_b)
UPDATE(h_update_b)

/* The count is made secret before another call, which leaves it so. */
CT void leak_count_kept(hctx_outer *h, const uint8_t *SECRET key)
{
    h->ctx.bitcount = key[0];
    h_touch_b(&h->ctx);
    h_update_b(&h->ctx, ipad, 64);
}

INIT(h_init_c)
FINAL(h_final_c)

/* The count is secret: the address h_final_c stores the padding at depends on it. */
CT void leak_final(hctx_outer *h, const uint8_t *SECRET key, uint8_t *out)
{
    h_init_c(&h->ctx);
    h->ctx.bitcount = (uint64_t)key[0] << 3;
    h_final_c(&h->ctx, out);
}

INIT(h_init_d)
PEEK(h_peek_d, 9)

/* The byte looked up is secret, its neighbours not. */
CT uint32_t leak_peek(hctx_outer *h, const uint8_t *SECRET key)
{
    h_init_d(&h->ctx);
    h->ctx.buffer[9] = key[1];
    return h_peek_d(&h->ctx);
}

TOUCH(h_touch_e)

/* The count is made secret before a call that leaves it so, and read in a later iteration of
 * a loop that stores through a pointer (which may alias it). */
CT uint32_t leak_loop(hctx_outer *h, const uint8_t *SECRET key, uint8_t *p, uint32_t n)
{
    h->ctx.bitcount = key[0];
    h_touch_e(&h->ctx);
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++) {
        p[i] = (uint8_t)i;
        if (i == 5) {
            acc += tbl[h->ctx.bitcount & 15];
        }
    }
    return acc;
}
