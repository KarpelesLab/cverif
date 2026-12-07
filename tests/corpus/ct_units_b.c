/* See ct_units.h.  Without UNITS_MUTANT this unit's copy of `put` (inlined into fb, which
 * is not marked) branches on its value: it is not the code fa calls. */
#ifndef UNITS_MUTANT
#define LEAKY_PUT
#endif
#include "ct_units.h"

void fb(unsigned char out[4], const uint32_t in)
{
    put(out, in);
}
