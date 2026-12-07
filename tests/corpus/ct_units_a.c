/* See ct_units.h.  UNITS_MUTANT: this unit's copy of `put`, the one kept out of line and
 * called by fa, branches on a secret: fa is not constant time. */
#ifdef UNITS_MUTANT
#define LEAKY_PUT
#endif
#include "ct_units.h"

void fa(unsigned char out[16], const uint32_t in[4])
{
    put(out, in[0] ^ in[1]);
    put(out + 4, in[1]);
    put(out + 8, in[2]);
    put(out + 12, in[3]);
    put(out + 1, in[3]);
    put(out + 2, in[3]);
}
