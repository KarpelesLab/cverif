/* Constant-time verification corpus (tests/ct.rs, `facts_*`, issue #74): what the calls of a
 * helper show of its arguments.  trezor-crypto's `hmac_sha256_Final(hctx, hmac)`, a separate
 * function, stores the digest through `hmac` (which, for all it knows, may point into
 * `*hctx`), then calls `sha256_Init(&hctx->ctx)`, which sets the byte count only for a
 * context that is not null, and `sha256_Update`, which branches on the count.  Its caller
 * passes the address of a local context: `hctx`, and `&hctx->ctx` 16 bytes further into the
 * same object, are not null, so the count `sha256_Init` sets is public whatever the digest
 * store made secret.  A call that gives the helper no secrets (from a function that is not
 * checked) imposes nothing; one that gives it secrets and shows nothing leaves nothing.
 *
 *   ct_*    PROVED constant time.
 *   leak_*  CT-VIOLATION: the facts do not hold at every call that gives the helper secrets
 *           (a context that may be null, from the only caller or from one of two marked
 *           ones), or the digest pointer points into the context, at a word the helper
 *           branches on.
 *   h_*     helpers, not marked; checked for their callers.  Each case has helpers of its own:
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
    uint8_t pad[16];
    uint32_t state[4];
    uint32_t count;
    uint8_t buf[16];
} ctx_t;

typedef struct {
    uint32_t flags;
    uint8_t key_pad[12];
    ctx_t ctx;
} hctx_t;

volatile uint32_t sink;

/* sha256_Init's shape: nothing for a null context; the key mixed into `pad` (secret), the
 * state and the count set (public). */
#define INIT(name)                                                  \
    NI void name(ctx_t *c, const uint8_t *key)                      \
    {                                                               \
        if (c == 0) {                                               \
            return;                                                 \
        }                                                           \
        for (int i = 0; i < 16; i++) {                              \
            c->pad[i] = key[i] ^ 0x5c;                              \
        }                                                           \
        for (int i = 0; i < 4; i++) {                               \
            c->state[i] = 0x6a09e667u + (uint32_t)i;                \
        }                                                           \
        c->count = 0;                                               \
    }

/* sha256_Update's shape: a branch on the count, the data mixed into the state. */
#define UPDATE(name)                                                \
    NI void name(ctx_t *c, const uint8_t *d, size_t len)            \
    {                                                               \
        uint32_t used = c->count & 15;                              \
        if (used != 0) {                                            \
            c->buf[used] ^= d[0];                                   \
        }                                                           \
        for (int i = 0; i < 4; i++) {                               \
            c->state[i] ^= d[i];                                    \
        }                                                           \
        c->count += (uint32_t)len;                                  \
    }

/* sha256_Final's shape, for what it leaves: a digest of the state and the key stored
 * through `out`. */
#define DIGEST(name)                                                \
    NI void name(const ctx_t *c, uint8_t *out, const uint8_t *key)  \
    {                                                               \
        for (int i = 0; i < 4; i++) {                               \
            out[i] = (uint8_t)(c->state[i] ^ key[i]);               \
        }                                                           \
    }

/* hmac_sha256_Final's shape: the digest, then the context set again and updated. */
#define FINAL(name, digest, init, update)                           \
    NI void name(hctx_t *hc, uint8_t *out, const uint8_t *key)      \
    {                                                               \
        digest(&hc->ctx, out, key);                                 \
        init(&hc->ctx, key);                                        \
        update(&hc->ctx, out, 4);                                   \
    }

INIT(h_init)
UPDATE(h_update)
DIGEST(h_digest)
FINAL(h_final, h_digest, h_init, h_update)

/* hmac_sha256's shape: a local context, set with the key, then finished. */
CT void ct_final(const uint8_t *SECRET key, uint8_t *out)
{
    hctx_t hc;
    h_init(&hc.ctx, key);
    h_update(&hc.ctx, key, 4);
    h_final(&hc, out, key);
}

/* The local context itself given to the finishing helper: the address it holds is not null. */
INIT(h_init_d)
UPDATE(h_update_d)
DIGEST(h_digest_d)

NI void h_final_d(ctx_t *c, uint8_t *out, const uint8_t *key)
{
    h_digest_d(c, out, key);
    h_init_d(c, key);
    h_update_d(c, out, 4);
}

CT void ct_final_direct(const uint8_t *SECRET key, uint8_t *out)
{
    ctx_t c;
    h_init_d(&c, key);
    h_final_d(&c, out, key);
}

/* The finishing helper is also called from a function that is not checked: that call gives
 * it no secrets in any run of a marked function, takes none of its results and imposes
 * nothing on what it assumes. */
INIT(h_init_u)
UPDATE(h_update_u)
DIGEST(h_digest_u)
FINAL(h_final_u, h_digest_u, h_init_u, h_update_u)

CT void ct_final_unchecked(const uint8_t *SECRET key, uint8_t *out)
{
    hctx_t hc;
    h_init_u(&hc.ctx, key);
    h_final_u(&hc, out, key);
}

void other_final_u(hctx_t *hc, uint8_t *out, const uint8_t *key)
{
    h_final_u(hc, out, key);
}

/* ----- mutants ----- */

/* The caller's context may be null: the init helper may then write nothing, and the count
 * holds what the digest store may have left there (the digest pointer may point to it). */
INIT(h_init_n)
UPDATE(h_update_n)
DIGEST(h_digest_n)

NI void h_final_n(ctx_t *c, uint8_t *out, const uint8_t *key)
{
    h_digest_n(c, out, key);
    h_init_n(c, key);
    h_update_n(c, out, 4);
}

CT void leak_final_null(ctx_t *c, uint8_t *out, const uint8_t *SECRET key)
{
    h_final_n(c, out, key);
}

/* The digest pointer points into the context, at the flags the helper branches on after the
 * digest: they hold a secret then. */
INIT(h_init_a)
UPDATE(h_update_a)
DIGEST(h_digest_a)

NI void h_final_a(hctx_t *hc, uint8_t *out, const uint8_t *key)
{
    h_digest_a(&hc->ctx, out, key);
    h_init_a(&hc->ctx, key);
    h_update_a(&hc->ctx, out, 4);
    if ((hc->flags & 1) != 0) {
        sink = 1;
    }
}

CT void leak_final_alias(const uint8_t *SECRET key)
{
    hctx_t hc;
    hc.flags = 2;
    h_init_a(&hc.ctx, key);
    h_final_a(&hc, (uint8_t *)&hc.flags, key);
}

/* Two marked callers give the finishing helper secrets: one a local context, the other a
 * context that may be null.  The helper is checked once for both, assuming what both show,
 * which is nothing of the context: both are violations (the first a false alarm, as for a
 * secret only one caller gives). */
INIT(h_init_m)
UPDATE(h_update_m)
DIGEST(h_digest_m)

NI void h_final_m(ctx_t *c, uint8_t *out, const uint8_t *key)
{
    h_digest_m(c, out, key);
    h_init_m(c, key);
    h_update_m(c, out, 4);
}

CT void leak_final_mixed_local(const uint8_t *SECRET key, uint8_t *out)
{
    ctx_t c;
    h_init_m(&c, key);
    h_final_m(&c, out, key);
}

CT void leak_final_mixed(ctx_t *c, uint8_t *out, const uint8_t *SECRET key)
{
    h_final_m(c, out, key);
}

/* A body with no C semantics elsewhere in the program does not call the
 * helpers above. It must not erase the facts of their checked callers. */
__attribute__((naked)) void unrelated_assembly(void)
{
#ifdef ASM_REFERENCE
    __asm__("bx lr\n.balign 4\n.word h_final");
#else
    __asm__("bx lr");
#endif
}
