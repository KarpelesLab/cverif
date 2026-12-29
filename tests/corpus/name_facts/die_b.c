/* A static function that returns, of the name of one that does not in another unit
   (die_a.c, stop_a.c), and two functions marked constant time that call it. */
#include "cverif.h"

static void die(volatile unsigned *status, unsigned code) __attribute__((noinline));

static void die(volatile unsigned *status, unsigned code)
{
    *status = code;
}

/* Branches on a secret; one arm calls die, which returns: the two runs take different
   times. */
CT unsigned leak_b(volatile unsigned *status, SECRET unsigned key, unsigned code)
{
    if (key & 1)
        die(status, code);
    return 3;
}

/* Calls die, which returns, and then loads from an address made of a secret. */
CT unsigned after_b(volatile unsigned *status, SECRET unsigned key, const unsigned char *tab, unsigned code)
{
    die(status, code);
    return tab[key & 15];
}
