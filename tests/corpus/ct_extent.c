/* Constant-time verification corpus (tests/ct.rs, `extent_*`, issue #74): helpers that
 * store secrets behind a pointer parameter, at known places (where, from the address the
 * parameter holds, is the helper's extent), as trezor-crypto's `sha256_Raw` writes its
 * digest into `hmac_sha256_Init`'s static `i_key_pad`, and `sha256_Update` hashes into a
 * context whose byte count it keeps public.  A caller takes as secret after the call only
 * the bytes the helper may have made secret: in a static object, behind a pointer
 * parameter, in a local object (`sha256_Raw`'s context, given to `sha256_Update` and then
 * to `sha256_Final`), and in a loop that calls such a helper.
 *
 *   ct_*    PROVED constant time.
 *   leak_*  CT-VIOLATION (or BOUNDED, for a leak in a later iteration of a loop): a helper
 *           branches on, or computes an address from, a byte that really is secret: the
 *           extents must cover every secret a helper stores.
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

/* sha256_Transform: the state mixed with the buffer, stored behind `out` (words 0 to 7). */
#define TRANSFORM(name)                                                     \
    NI void name(const uint32_t *in, const uint8_t *data, uint32_t *out)    \
    {                                                                       \
        uint32_t a = in[0];                                                 \
        for (int i = 0; i < 64; i++) {                                      \
            a = ((a << 3) | (a >> 29)) + data[i];                           \
        }                                                                   \
        for (int i = 0; i < 8; i++) {                                       \
            out[i] = in[i] ^ a;                                             \
        }                                                                   \
    }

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

/* sha256_Update: branches on the count of bytes already hashed; whole blocks transformed in
 * a loop, then the count brought up to date.  `extra` is added to the
 * count on the way out (0, or a secret byte in a mutant). */
#define UPDATE(name, tr, extra)                                     \
    NI void name(hctx_inner *c, const uint8_t *d, size_t len)       \
    {                                                               \
        uint32_t used = (uint32_t)(c->bitcount >> 3) & 63;          \
        if (used != 0) {                                            \
            c->buffer[used] ^= d[0];                                \
        }                                                           \
        for (size_t i = 0; i + 64 <= len; i += 64) {                \
            tr(c->state, d + i, c->state);                          \
        }                                                           \
        c->bitcount += ((uint64_t)len << 3) + (extra);              \
    }

/* sha256_Final: the padding goes where the count says; the digest stored behind `out`. */
#define FINAL(name, tr)                                             \
    NI void name(hctx_inner *c, uint8_t *out)                       \
    {                                                               \
        uint32_t used = (uint32_t)(c->bitcount >> 3) & 63;          \
        c->buffer[used] = 0x80;                                     \
        tr(c->state, c->buffer, c->state);                          \
        for (int i = 0; i < 8; i++) {                               \
            out[i] = (uint8_t)c->state[i];                          \
        }                                                           \
    }

/* sha256_Raw: a local context through init, update and final. */
#define RAW(name, init, update, final)                                      \
    NI void name(const uint8_t *d, size_t len, uint8_t *out)                \
    {                                                                       \
        hctx_inner c;                                                       \
        init(&c);                                                           \
        update(&c, d, len);                                                 \
        final(&c, out);                                                     \
    }

TRANSFORM(h_tr)
INIT(h_init)
UPDATE(h_update, h_tr, 0)
FINAL(h_final, h_tr)
RAW(h_raw, h_init, h_update, h_final)

/* The padded key, as KeepKey's `static CONFIDENTIAL uint8_t i_key_pad[]`. */
static uint8_t ipad[64];

/* hmac_sha256_Init: a long key hashed into the static buffer by a helper, then the padded
 * key beside the hash context, which is initialised and updated. */
CT void ct_hinit(hctx_outer *h, const uint8_t *SECRET key, uint32_t keylen)
{
    if (keylen > 64) {
        h_raw(key, keylen, ipad);
    } else {
        for (int i = 0; i < 64; i++) {
            ipad[i] = key[i] + 1;
        }
    }
    for (int i = 0; i < 64; i++) {
        h->o_key_pad[i] = ipad[i] ^ 0x5c;
        ipad[i] ^= 0x36;
    }
    h_init(&h->ctx);
    h_update(&h->ctx, ipad, 64);
}

/* A digest into a byte array behind a parameter: the bytes past it stay public. */
NI void h_put(uint8_t *p, const uint8_t *SECRET k)
{
    for (int i = 0; i < 8; i++) {
        p[i] = k[i];
    }
}

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};
static uint8_t box[32];

CT uint32_t ct_past(const uint8_t *SECRET key)
{
    box[20] = 3;
    h_put(box, key);
    return tbl[box[20] & 15];
}

/* ----- mutants ----- */

TRANSFORM(h_tr_a)
INIT(h_init_a)
UPDATE(h_update_a, h_tr_a, d[1])
FINAL(h_final_a, h_tr_a)
RAW(h_raw_a, h_init_a, h_update_a, h_final_a)

/* The update helper stores a secret into the count of the local context: the final helper
 * stores the padding at an address that depends on it. */
CT void leak_raw(const uint8_t *SECRET key, uint8_t *out)
{
    h_raw_a(key, 64, out);
}

static uint8_t ipad_b[64];

/* A memzero that branches on the bytes it clears: the static buffer holds the key. */
NI void h_zero_b(uint8_t *p, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        if (p[i] != 0) {
            p[i] = 0;
        }
    }
}

CT void leak_zero(const uint8_t *SECRET key)
{
    for (int i = 0; i < 64; i++) {
        ipad_b[i] = key[i] ^ 0x36;
    }
    h_zero_b(ipad_b, 64);
}

TRANSFORM(h_tr_c)
INIT(h_init_c)
UPDATE(h_update_c, h_tr_c, 0)

/* An update given a length that depends on the key: its loop branches on it. */
CT void leak_len(hctx_outer *h, const uint8_t *SECRET key)
{
    h_init_c(&h->ctx);
    h_update_c(&h->ctx, key, key[0]);
}

static uint8_t box_d[32];

/* The byte the helper made secret is looked up. */
CT uint32_t leak_put(const uint8_t *SECRET key)
{
    h_put(box_d, key);
    return tbl[box_d[5] & 15];
}

TRANSFORM(h_tr_e)
INIT(h_init_e)

/* A loop whose body stores a secret into the count: the next iteration branches on it. */
NI void h_update_e(hctx_inner *c, const uint8_t *d, size_t len)
{
    while (len >= 64) {
        uint32_t used = (uint32_t)(c->bitcount >> 3) & 63;
        if (used != 0) {
            c->buffer[used] ^= 1;
        }
        h_tr_e(c->state, d, c->state);
        c->bitcount += 512 + d[0];
        len -= 64;
        d += 64;
    }
}

CT void leak_loop(hctx_outer *h, const uint8_t *SECRET key, size_t len)
{
    h_init_e(&h->ctx);
    h_update_e(&h->ctx, key, len);
}
