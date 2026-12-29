/* See `external.c`: read with it, and not part of the object. */
#include "cverif.h"
#include <stdint.h>

CT uint32_t far_mix(SECRET uint32_t k, uint32_t p) {
    return (k ^ p) * 5;
}
