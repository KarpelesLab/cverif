/* The function of `fitted.c`, given the secret itself: its early exit tells where the key
 * first differs from the bytes it is compared with.  The compiler fits it to its callers
 * the same way, so a check under the source's signature is not one of this code. */
#include "cverif.h"
#include <stddef.h>
#include <stdint.h>

#define NOINLINE __attribute__((noinline))
extern const uint8_t sbox[256];
const uint8_t sbox[256] = {1, 2, 3};

static NOINLINE int cmp_var(const void *s1, const void *s2, size_t n) {
    const unsigned char *p1 = s1, *p2 = s2;
    size_t i;
    for (i = 0; i < n; i++) {
        int diff = p1[i] - p2[i];
        if (diff != 0) {
            return diff;
        }
    }
    return 0;
}

static const unsigned char expect[32] = {1,  2,  3,  4,  5,  6,  7,  8,  9,  10, 11, 12, 13, 14, 15, 16,
                                         17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32};

int selftest(const unsigned char *out) {
    return cmp_var(out, expect, 32) == 0;
}

NOINLINE uint32_t check_key(const uint32_t *key, const unsigned char *PUBLIC seen) {
    uint32_t k = key[0];
    if (cmp_var(key, seen, 16) == 0) {
        k ^= key[1];
    }
    return k;
}

CT uint32_t leak_sign(const uint32_t *SECRET key, const unsigned char *PUBLIC seen) {
    return check_key(key, seen) ^ key[3];
}

/* A second one: its loop ends early on public bytes only, and what leaks is a table read
 * at `x` after the loop.  Verified alone it differs from the source (for a length of
 * zero) before that read is reached: the leak is only seen where its code is followed
 * from the function that gives it the secret. */
static NOINLINE uint32_t scan(const unsigned char *p, size_t n, uint32_t x) {
    uint32_t acc = 0;
    size_t i;
    for (i = 0; i < n; i++) {
        if (p[i] == 0) {
            return acc;
        }
        acc += p[i];
    }
    return acc ^ sbox[x & 255];
}

uint32_t scantest(const unsigned char *out) {
    return scan(out, 32, 5);
}

/* Gives it nothing secret but the memory of the key, which it does not read. */
NOINLINE uint32_t scan_public(const uint32_t *key, const unsigned char *PUBLIC algo, size_t algolen) {
    uint32_t k = key[0];
    if (algolen == 13) {
        k ^= scan(algo, algolen, 9);
    }
    return k;
}

CT uint32_t scan_sign(const uint32_t *SECRET key, const unsigned char *PUBLIC algo, size_t algolen) {
    return scan_public(key, algo, algolen) ^ key[3];
}

/* Gives it a word of the key to read the table at. */
NOINLINE uint32_t scan_key(const uint32_t *key, const unsigned char *PUBLIC algo, size_t algolen) {
    uint32_t k = key[0];
    if (algolen == 13) {
        k ^= scan(algo, algolen, key[1]);
    }
    return k;
}

CT uint32_t scan_leak(const uint32_t *SECRET key, const unsigned char *PUBLIC algo, size_t algolen) {
    return scan_key(key, algo, algolen) ^ key[3];
}
