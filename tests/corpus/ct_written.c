/* Constant-time verification corpus (tests/ct.rs, `written_*`, issue #74): a local object the
 * source leaves indeterminate, given to a helper that is given secrets and writes some of its
 * words, as trezor-crypto's `hmac_sha256` gives its local context to `hmac_sha256_Init`, then
 * to `sha256_Update` (which branches on the byte count `sha256_Init` set to 0) and
 * `sha256_Final`.  After the call the bytes the helper writes on every path that returns are
 * public, but those it may make secret; the rest of the object still holds what it held, in
 * the binary whatever its stack held.  A helper that writes words of its caller's memory
 * gives them a public value even where the caller had stored a secret there.
 *
 *   ct_*    PROVED constant time.
 *   leak_*  CT-VIOLATION: the helper branches on, or computes an address from, a byte that is
 *           secret (written with a secret, or left as it was where it may be an earlier
 *           secret: on one path, or where the init helper was given a null pointer).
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
    uint8_t pad[16];
    uint32_t state[4];
    uint32_t count;
    uint8_t buf[16];
} ctx_t;

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};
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

/* sha256_Update's shape: a branch on the count, the data mixed into the buffer. */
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

INIT(h_init)
UPDATE(h_update)

/* Reads the context after the calls (so that the compiler keeps them). */
#define USE(name)                                                   \
    NI void name(const ctx_t *c)                                    \
    {                                                               \
        sink = c->count;                                            \
    }

USE(h_use)

/* hmac_sha256's shape: an indeterminate local context, initialised with the key, updated with
 * the message. */
CT void ct_local(const uint8_t *SECRET key, const uint8_t *SECRET msg, size_t len)
{
    ctx_t c;
    h_init(&c, key);
    h_update(&c, msg, len);
    h_use(&c);
}

/* The pointer itself is public: a helper may branch on the address it holds. */
NI void h_addr(const ctx_t *c)
{
    if (((uintptr_t)c & 4) != 0) {
        sink = 1;
    }
}

/* A word next to the secret ones, which the init helper gave a public value. */
NI void h_peek_count(const ctx_t *c)
{
    if (c->count != 0) {
        sink = 2;
    }
}

CT void ct_addr(const uint8_t *SECRET key)
{
    ctx_t c;
    h_init(&c, key);
    h_addr(&c);
    h_peek_count(&c);
}

/* A word the caller had made secret, which a helper then writes with a public value: an
 * update after it may branch on it. */
NI void h_set_count(ctx_t *c, uint32_t n)
{
    c->count = n;
}

INIT(h_init_r)
UPDATE(h_update_r)

CT void ct_rewritten(ctx_t *c, const uint8_t *SECRET key)
{
    h_init_r(c, key);
    c->count = key[3];
    h_set_count(c, 4);
    h_update_r(c, key, 4);
}

/* ----- mutants ----- */

/* A helper branches on a secret word through the pointer. */
NI void h_peek_pad(const ctx_t *c)
{
    if (c->pad[3] != 0) {
        sink = 3;
    }
}

INIT(h_init_a)

CT void leak_pad(const uint8_t *SECRET key)
{
    ctx_t c;
    h_init_a(&c, key);
    h_peek_pad(&c);
}

/* The init helper writes the count on one path only: on the other, the count holds what the
 * stack held, perhaps an earlier secret. */
NI void h_init_b(ctx_t *c, const uint8_t *key, size_t n)
{
    for (int i = 0; i < 16; i++) {
        c->pad[i] = key[i] ^ 0x5c;
    }
    if (n > 3) {
        c->count = 0;
    }
}

UPDATE(h_update_b)
USE(h_use_b)

CT void leak_stale(const uint8_t *SECRET key, const uint8_t *SECRET msg, size_t n)
{
    ctx_t c;
    h_init_b(&c, key, n);
    h_update_b(&c, msg, n);
    h_use_b(&c);
}

/* The init helper writes the count with a secret. */
NI void h_init_c(ctx_t *c, const uint8_t *key)
{
    for (int i = 0; i < 16; i++) {
        c->pad[i] = key[i] ^ 0x5c;
    }
    c->count = key[0];
}

CT uint32_t leak_count(const uint8_t *SECRET key)
{
    ctx_t c;
    h_init_c(&c, key);
    return tbl[c.count & 15];
}

/* The words a helper writes count only where they are written: given a pointer that may be
 * null, the init helper may write nothing, and the secret stored where the count may be
 * (`cnt` may point to it) stays. */
INIT(h_init_d)
UPDATE(h_update_d)

CT void leak_null(ctx_t *c, uint32_t *cnt, const uint8_t *SECRET key)
{
    *cnt = key[1];
    h_init_d(c, key);
    h_update_d(c, key, 4);
}

/* The rewriting helper writes the count only on one path. */
NI void h_set_count_e(ctx_t *c, uint32_t n)
{
    if (n > 2) {
        c->count = n;
    }
}

UPDATE(h_update_e)

CT void leak_rewritten(ctx_t *c, const uint8_t *SECRET key, uint32_t n)
{
    c->count = key[2];
    h_set_count_e(c, n);
    h_update_e(c, key, 4);
}
