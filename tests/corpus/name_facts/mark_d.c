/* See mark_c.c: the function of external linkage, not marked, given a secret. */
#include <stdint.h>
#include "cverif.h"

extern uint32_t mix(uint32_t k, uint32_t n);

CT uint32_t top_d(SECRET uint32_t key)
{
    return mix(key, 1) + 1;
}
