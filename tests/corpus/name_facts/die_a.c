/* A static function that does not return, inline in its caller.  Another unit has a static
   function of the same name that returns (die_b.c). */
static void die(volatile unsigned *status, unsigned code) __attribute__((noreturn));

static void die(volatile unsigned *status, unsigned code)
{
    *status = code;
    for (;;) {
    }
}

unsigned check_a(volatile unsigned *status, unsigned x)
{
    if (x > 9)
        die(status, x);
    return x + 1;
}
