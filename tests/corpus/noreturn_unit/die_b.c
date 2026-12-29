/* A static function that returns, of the name of one that does not in another unit
   (die_a.c), and a caller that goes on after the call. */
static void die(volatile unsigned *status, unsigned code) __attribute__((noinline));

static void die(volatile unsigned *status, unsigned code)
{
    *status = code;
}

unsigned check_b(volatile unsigned *status, unsigned x)
{
    if (x > 9) {
        die(status, x);
        return 7;
    }
    return x + 1;
}
