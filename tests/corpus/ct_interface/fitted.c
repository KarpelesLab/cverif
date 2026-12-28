/* An internal function that the compiler fits to its callers, given what a function marked
 * constant time has (issue #270).
 *
 * `cmp_var` is called with lengths that are never zero, so GCC drops the test of its
 * loop's entry and keeps its name: compared with the source under the source's signature
 * it differs (for a length of zero), and it is the source's function as its callers call
 * it.  `nonce` gives it public bytes only, in a run of `sign` that holds a secret key. */
#include "cverif.h"
#include <stddef.h>
#include <stdint.h>

#define NOINLINE __attribute__((noinline))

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

static const unsigned char tag[13] = {'B', 'I', 'P', '0', '3', '4', '0', '/', 'n', 'o', 'n', 'c', 'e'};
static const unsigned char expect[32] = {1,  2,  3,  4,  5,  6,  7,  8,  9,  10, 11, 12, 13, 14, 15, 16,
                                         17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32};

int selftest(const unsigned char *out) {
    return cmp_var(out, expect, 32) == 0;
}

NOINLINE uint32_t nonce(const uint32_t *key, const unsigned char *PUBLIC algo, size_t algolen) {
    uint32_t k = key[0];
    if (algolen == sizeof(tag) && cmp_var(algo, tag, algolen) == 0) {
        k ^= key[1];
    } else {
        k += key[2];
    }
    return k;
}

CT uint32_t sign(const uint32_t *SECRET key, const unsigned char *PUBLIC algo, size_t algolen) {
    return nonce(key, algo, algolen) ^ key[3];
}
