/* Functions marked constant time that have no code of their own in the image.
 *
 * A marked function is checked where it is verified as a function.  These are not: the
 * only code of one is a copy built for the one table every caller passes, another is put
 * inline in each caller, a third is called by nothing.  Each is to have a result that
 * says so, and none is to read as checked. */
#include "cverif.h"
#include <stddef.h>
#include <stdint.h>

#define NOINLINE __attribute__((noinline))
extern const uint8_t sbox[256];
const uint8_t sbox[256] = {1, 2, 3};

static const unsigned char expect[32] = {1,  2,  3,  4,  5,  6,  7,  8,  9,  10, 11, 12, 13, 14, 15, 16,
                                         17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32};

/* Every caller passes `expect` and 32: GCC builds one copy for them, with the table and
 * the length in it (`cmp_marked.constprop.0`), which is the source's function under no
 * calling interface.  It leaks where the bytes marked secret first differ. */
CT static NOINLINE int cmp_marked(const void *SECRET s1, const void *PUBLIC s2, size_t n) {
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

int selftest(const unsigned char *out) {
    return cmp_marked(out, expect, 32) == 0;
}

int shorttest(const unsigned char *out) {
    return cmp_marked(out + 1, expect, 32) == 0;
}

/* Inline in each caller.  It reads a table at what it marks secret. */
CT static inline uint32_t look(SECRET uint32_t i, uint32_t a) {
    return sbox[i & 255] + a;
}

/* Marked, and passes its own secret for the one `look` marks: its check is a check of
 * the code of `look` for that mark, and finds the leak. */
CT uint32_t top_look(SECRET uint32_t k, uint32_t a) {
    return look(k, a) + 1;
}

/* Not marked: nothing checks the code of `look` here. */
uint32_t other_look(uint32_t k, uint32_t a) {
    return look(a, k) + 2;
}

/* Marked, and passes a value that is not its secret: the mark of `look` is not applied. */
CT uint32_t mixed_look(SECRET uint32_t k, uint32_t a) {
    return look(a, k) + 3;
}

/* Called by nothing: no code. */
CT static uint32_t unused_ct(SECRET uint32_t k) {
    return k * 3;
}

/* Declared, and defined nowhere. */
CT uint32_t ext_mix(SECRET uint32_t k, uint32_t p);

/* One that has code of its own, as before. */
CT uint32_t plain_ct(SECRET uint32_t k, uint32_t p) {
    return (k ^ p) + 1;
}
