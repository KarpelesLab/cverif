/* Constant-time verification corpus (tests/ct.rs, `long_violation_lists_*`, issue #111):
 * every violation of a long straight-line function is listed, however many there are, and
 * a list that is cut short says so.  Table-based AES rounds, every table load indexed by
 * the state (secret: the input and the key schedule are).
 *
 *   leak_rounds3   three rounds, no branch: 48 table loads, each listed.
 *   leak_gladman   Gladman's shape: tests of a secret round count, then a switch on it whose
 *                  cases fall through into the rounds: each test, and every table load of
 *                  every case, listed. */
#include <stdint.h>
#include "cverif.h"

/* The four tables, of values that differ. */
#define A(i) ((uint32_t)(i) * 0x9e3779b1u ^ 0x5bd1e995u)
#define V4(i) A(i), A((i) + 1), A((i) + 2), A((i) + 3)
#define V16(i) V4(i), V4((i) + 4), V4((i) + 8), V4((i) + 12)
#define V64(i) V16(i), V16((i) + 16), V16((i) + 32), V16((i) + 48)
#define V256(i) V64(i), V64((i) + 64), V64((i) + 128), V64((i) + 192)
#if defined EXTERN_TABLE
/* Defined in another unit (`long_violation_lists_extern_table`): its contents are unknown, and
   it cannot change, so that the binary may read it after its stores through `out`. */
extern const uint32_t T[1024];
#elif defined MODIFIABLE_TABLE
/* The same table, modifiable: a store through `out` may land in it. */
extern uint32_t T[1024];
#else
static const uint32_t T[1024] = {V256(0), V256(256), V256(512), V256(768)};
#endif

typedef struct {
    uint32_t ks[60];
} ctx_t;

/* A wrong binary (`extern_table_mutants_are_rejected`) is built with SHIFT 23. */
#ifndef SHIFT
#define SHIFT 24
#endif

#define ROUND(K, k)                                                                                 \
    e = T[a & 255] ^ T[256 + ((b >> 8) & 255)] ^ T[512 + ((c >> 16) & 255)] ^ T[768 + (d >> SHIFT)] ^\
        (K)[4 * (k)];                                                                           \
    f = T[b & 255] ^ T[256 + ((c >> 8) & 255)] ^ T[512 + ((d >> 16) & 255)] ^ T[768 + (a >> 24)] ^  \
        (K)[4 * (k) + 1];                                                                       \
    g = T[c & 255] ^ T[256 + ((d >> 8) & 255)] ^ T[512 + ((a >> 16) & 255)] ^ T[768 + (b >> 24)] ^  \
        (K)[4 * (k) + 2];                                                                       \
    h = T[d & 255] ^ T[256 + ((a >> 8) & 255)] ^ T[512 + ((b >> 16) & 255)] ^ T[768 + (c >> 24)] ^  \
        (K)[4 * (k) + 3];                                                                       \
    a = e;                                                                                         \
    b = f;                                                                                         \
    c = g;                                                                                         \
    d = h;

CT void leak_rounds3(const uint32_t *SECRET in, uint32_t *out, const ctx_t *SECRET cx)
{
    uint32_t a = in[0] ^ cx->ks[0], b = in[1] ^ cx->ks[1], c = in[2] ^ cx->ks[2], d = in[3] ^ cx->ks[3];
    uint32_t e, f, g, h;
    ROUND(cx->ks, 1)
    ROUND(cx->ks, 2)
    ROUND(cx->ks, 3)
    out[0] = a;
    out[1] = b;
    out[2] = c;
    out[3] = d;
}

typedef struct {
    uint32_t ks[60];
    uint8_t inf[4];
} gctx_t;

CT int leak_gladman(const uint32_t *SECRET in, uint32_t *out, const gctx_t *SECRET cx)
{
    const uint32_t *kp;
    uint32_t a, b, c, d, e, f, g, h;
    if (cx->inf[0] != 10 * 16 && cx->inf[0] != 12 * 16 && cx->inf[0] != 14 * 16)
        return 1;
    kp = cx->ks;
    a = in[0] ^ kp[0];
    b = in[1] ^ kp[1];
    c = in[2] ^ kp[2];
    d = in[3] ^ kp[3];
    switch (cx->inf[0]) {
    case 14 * 16:
        ROUND(kp, 1)
        kp += 4;
        /* fall through */
    case 12 * 16:
        ROUND(kp, 1)
        kp += 4;
        /* fall through */
    case 10 * 16:
        ROUND(kp, 1)
        ROUND(kp, 2)
    }
    out[0] = a;
    out[1] = b;
    out[2] = c;
    out[3] = d;
    return 0;
}
