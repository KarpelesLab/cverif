/* A static function declared not to return whose body returns (calling it is undefined),
   and a function marked constant time that calls it where its secret is odd.  Its body is
   that of the static function of the same name in die_b.c, which is not declared so: the
   same code fits both, and which of the two a piece of that code is cannot be told. */
#include "cverif.h"

static void die(volatile unsigned *status, unsigned code) __attribute__((noreturn, noinline));

static void die(volatile unsigned *status, unsigned code)
{
    *status = code;
}

CT unsigned guard_t(volatile unsigned *status, SECRET unsigned key, unsigned code)
{
    if (key & 1)
        die(status, code);
    return 3;
}
