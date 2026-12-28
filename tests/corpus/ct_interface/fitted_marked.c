/* Internal functions that are themselves marked constant time, and that the compiler fits
 * to their callers: their marks name parameters of the source, and the code is the
 * source's only as its callers call it.  Their claims are not established, and not made. */
#include "cverif.h"
#include <stddef.h>
#include <stdint.h>

#define NOINLINE __attribute__((noinline))

/* Never called with a length of zero: GCC drops the test of the loop's entry. */
CT static NOINLINE int cmp_marked(const void *PUBLIC s1, const void *PUBLIC s2, size_t n, SECRET uint32_t k) {
    const unsigned char *p1 = s1, *p2 = s2;
    size_t i;
    for (i = 0; i < n; i++) {
        int diff = p1[i] - p2[i];
        if (diff != 0) {
            return diff ^ (int)(k & 1);
        }
    }
    return 0;
}

static const unsigned char expect[32] = {1,  2,  3,  4,  5,  6,  7,  8,  9,  10, 11, 12, 13, 14, 15, 16,
                                         17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32};
static const unsigned char other[16] = {3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8, 9, 7, 9, 3};

int selftest(const unsigned char *out, uint32_t k) {
    return cmp_marked(out, expect, 32, k) == 0;
}

/* (A length the caller has compared, not a constant: what the callers pass is not told
 * by their arguments alone, and the function is proved as they call it.) */
int shorttest(const unsigned char *out, size_t len, uint32_t k) {
    return len == 13 && cmp_marked(out, other, len, k) == 0;
}

/* A parameter nothing reads: clang leaves it out and keeps the name (GCC names the code
 * `mix_marked.isra.0`, and says which parameter is gone: checked under that interface). */
CT static NOINLINE uint32_t mix_marked(SECRET uint32_t a, uint32_t unused, SECRET uint32_t b) {
    (void)unused;
    return (a ^ (b << 3)) + (a >> 5);
}

uint32_t use_mix(uint32_t k, uint32_t p) {
    return mix_marked(k, p, k + p) ^ mix_marked(p, k, k);
}
