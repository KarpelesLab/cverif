/* Internal functions the compiler builds more than once, each copy for some of the calls
 * (a constant one caller passes is built into its copy, and the parameter is gone from
 * it).  What is constant time for one copy says nothing of the other. */
#include "cverif.h"
#include <stddef.h>
#include <stdint.h>

#define NOINLINE __attribute__((noinline))
extern const uint8_t sbox[256];
const uint8_t sbox[256] = {1, 2, 3};

/* Leaks `x` for one value of `mode` only. */
static NOINLINE uint32_t sel(uint32_t x, uint32_t y, uint32_t mode) {
    uint32_t r = x * 3 + y;
    r ^= r >> 7;
    r += y * 5;
    if (mode == 7) {
        r ^= sbox[x & 255];
    }
    r ^= r << 3;
    return r + x;
}

/* The copy for this constant has no table. */
CT uint32_t sel_plain(SECRET uint32_t k, uint32_t p) {
    return sel(k, p, 0) + sel(k + 1, p, 0);
}

/* The copy for this one reads the table at the secret. */
CT uint32_t sel_table(SECRET uint32_t k, uint32_t p) {
    return sel(k, p, 7) + sel(k + 1, p, 7);
}

/* Reads the table at `idx`. */
static NOINLINE uint32_t pick(uint32_t a, uint32_t idx) {
    uint32_t r = a * 7;
    r ^= r >> 3;
    r += sbox[idx & 255];
    r ^= r << 5;
    return r + a;
}

/* `idx` is a constant here: the copy for these calls is not passed it, and the secret is
 * in the parameter that copy does take. */
CT uint32_t pick_fixed(SECRET uint32_t k, uint32_t p) {
    return pick(k, 3) + pick(k + p, 3);
}

/* The secret is in the parameter the other copy does not have. */
CT uint32_t pick_secret(SECRET uint32_t k, uint32_t p) {
    return pick(p, k) + pick(p + 1, k + 1);
}
