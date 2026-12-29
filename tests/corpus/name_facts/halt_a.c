/* See halt.h: this unit's copy of halt, and a function marked constant time that stops in
   it where its secret is odd. */
#include "cverif.h"
#include "halt.h"

CT unsigned guard_ha(volatile unsigned *status, SECRET unsigned key, unsigned code)
{
    if (key & 1)
        halt(status, code);
    return 3;
}
