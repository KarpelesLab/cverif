/* Functions marked constant time whose code is not in the object that is verified: one
 * that is only declared, and one that another source file defines (`external_far.c`,
 * read with this one, and built into another object). */
#include "cverif.h"
#include <stdint.h>

CT uint32_t ext_mix(SECRET uint32_t k, uint32_t p);
CT uint32_t far_mix(SECRET uint32_t k, uint32_t p);

CT uint32_t calls_ext(SECRET uint32_t k, uint32_t p) {
    return ext_mix(k, p) + 1;
}

CT uint32_t calls_far(SECRET uint32_t k, uint32_t p) {
    return far_mix(k, p) + 2;
}
