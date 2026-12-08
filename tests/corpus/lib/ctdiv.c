/* A constant-time function that divides public operands with the library's division (on
   ARMv6-M): its result rests on the routine's code dividing, whatever the run checks. */
#include "cverif.h"
CT unsigned ct_skip_div(unsigned a, unsigned b, SECRET unsigned skip)
{
    unsigned m = 0u - (skip & 1);
    unsigned q = a / (b | 1);
    return (a & m) | (q & ~m);
}
void _start(void) { for (;;) {} }
