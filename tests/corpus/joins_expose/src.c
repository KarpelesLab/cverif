/* A retry loop that hands the address of a local (`recid`) to external code on some of its
 * paths only, as Trezor One 1.14.3's zkp_ecdsa_sign_digest does (tests/joins.rs,
 * `gcc13_local_exposed_after_refutations`; sign-gcc13.s is GCC 13.3's code for it). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    int id;
} curve_t;
typedef struct ctx_s ctx_t;
typedef struct {
    unsigned char data[65];
} rsig_t;
typedef int (*nonce_fn)(unsigned char *nonce, const unsigned char *msg, const unsigned char *key,
                        const unsigned char *algo, void *data, unsigned int attempt);

extern const curve_t curve_k1;
extern const nonce_fn nonce_rfc6979;
extern ctx_t *ctx_acquire(void);
extern void ctx_release(void);
extern const ctx_t *ctx_read_only(void);
extern int ctx_randomize(ctx_t *c);
extern int sign_recoverable(const ctx_t *c, rsig_t *sig, const unsigned char *msg,
                            const unsigned char *key, nonce_fn f, const void *data);
extern int serialize_compact(const ctx_t *c, unsigned char *out, int *recid, const rsig_t *sig);
extern void wipe(void *p, size_t n);

static bool is_zero_digest(const uint8_t *digest)
{
    const uint8_t zeroes[32] = {0};
    return memcmp(digest, zeroes, 32) == 0;
}

int sign_digest(const curve_t *curve, const uint8_t *key, const uint8_t *digest, uint8_t *sig,
                uint8_t *pby, int (*is_canonical)(uint8_t by, uint8_t sig[64]))
{
    if (curve != &curve_k1)
        return 1;
    int result = 0;
    if (result == 0) {
        if (is_zero_digest(digest))
            result = 1;
    }
    ctx_t *c = NULL;
    if (result == 0) {
        c = ctx_acquire();
        if (c == NULL)
            result = 1;
    }
    uint16_t retry = 0;
    int recid = 0;
    do {
        if (retry >= 10000)
            result = 1;
        if (result == 0) {
            if (ctx_randomize(c) != 0)
                result = 1;
        }
        rsig_t rs = {0};
        if (result == 0) {
            uint8_t nonce_data[32] = {0};
            void *nonce = NULL;
            if (retry != 0) {
                nonce_data[0] = retry & 0xff;
                nonce_data[1] = (retry >> 8) & 0xff;
                nonce = nonce_data;
            }
            if (sign_recoverable(c, &rs, digest, key, nonce_rfc6979, nonce) != 1)
                result = 1;
        }
        if (result == 0) {
            const ctx_t *ro = ctx_read_only();
            if (serialize_compact(ro, sig, &recid, &rs) != 1)
                result = 1;
            if (pby != NULL)
                *pby = (uint8_t)recid;
        }
        wipe(&rs, sizeof(rs));
        retry += 1;
    } while (result == 0 && is_canonical != NULL && !is_canonical(recid, sig));
    if (c) {
        ctx_release();
        c = NULL;
    }
    return result;
}
