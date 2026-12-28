/* Internal functions with a parameter the compiler leaves out, so that the parameters
 * after it are passed one register down (GCC names the code `f.isra.0`, clang keeps the
 * name).  A check of constant time made under the source's signature would take the
 * secret for the register the code no longer reads, or reads another parameter in. */
#include "cverif.h"
#include <stddef.h>
#include <stdint.h>

#define NOINLINE __attribute__((noinline))
extern const uint8_t sbox[256];
const uint8_t sbox[256] = {1, 2, 3};

/* Constant time whatever is secret. */
static NOINLINE uint32_t mix_unused(uint32_t a, uint32_t unused, uint32_t b) {
    (void)unused;
    return (a ^ (b << 3)) + (a >> 5);
}

NOINLINE uint32_t help_mix(uint32_t k, uint32_t p) {
    return mix_unused(k, p, k + p) ^ mix_unused(p, k, k);
}

CT uint32_t ct_top(SECRET uint32_t k, uint32_t p) {
    return help_mix(k, p) + 1;
}

/* A table is read at the last parameter: the one that moved down. */
static NOINLINE uint32_t look_unused(uint32_t a, uint32_t unused, uint32_t b) {
    (void)unused;
    return sbox[b & 255] + a;
}

/* The secret is given in the parameter that moved: a leak. */
NOINLINE uint32_t help_look(uint32_t k, uint32_t p) {
    return look_unused(p, p, k) ^ look_unused(p + 1, p, k);
}

CT uint32_t leak_top(SECRET uint32_t k, uint32_t p) {
    return help_look(k, p) + 1;
}

/* The secret is given in the parameter that is left out: nothing reads it. */
NOINLINE uint32_t help_drop(uint32_t k, uint32_t p) {
    return look_unused(p, k, p) ^ look_unused(p + 1, k, p + 2);
}

CT uint32_t drop_top(SECRET uint32_t k, uint32_t p) {
    return help_drop(k, p) + 1;
}
