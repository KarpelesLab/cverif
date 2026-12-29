/* A static function that returns, of the name of one that does not in another unit
   (spin_a.c): the compiler has it inline. */
static void spin(volatile unsigned *status, unsigned code)
{
    *status = code;
}

unsigned held_b(volatile unsigned *status, unsigned x)
{
    if (x > 9) {
        spin(status, x);
        return 7;
    }
    return x + 1;
}
