/* A static function that does not return.  Another unit has a static function of the same
   name that only computes a value (pure_b.c). */
static void scale(volatile unsigned *status, unsigned code) __attribute__((noreturn));

static void scale(volatile unsigned *status, unsigned code)
{
    *status = code;
    for (;;) {
    }
}

unsigned fail_a(volatile unsigned *status, unsigned x)
{
    if (x > 9)
        scale(status, x);
    return x + 1;
}
