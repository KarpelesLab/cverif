/* A static function that does not return and that the compiler keeps as a function, and a
   caller of it: the code after the call is left out.  Another unit has a static function
   of the same name that returns (spin_b.c). */
static void spin(volatile unsigned *status, unsigned code) __attribute__((noreturn, noinline));

static void spin(volatile unsigned *status, unsigned code)
{
    *status = code;
    for (;;) {
    }
}

unsigned held_a(volatile unsigned *status, unsigned x)
{
    if (x > 9)
        spin(status, x);
    return x + 1;
}
