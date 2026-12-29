/* A static function that does not return, with code of its own, and a function marked
   constant time that stops in it where its secret is odd: constant time for the runs that
   return.  Another unit has a static function of the same name that returns (die_b.c). */
#include "cverif.h"

static void die(volatile unsigned *status, unsigned code) __attribute__((noreturn, noinline));

static void die(volatile unsigned *status, unsigned code)
{
    *status = code;
    for (;;) {
    }
}

CT unsigned guard_a(volatile unsigned *status, SECRET unsigned key, unsigned code)
{
    if (key & 1)
        die(status, code);
    return 3;
}
