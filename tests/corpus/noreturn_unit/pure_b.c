/* A static function that only computes a value, of the name of one that does not return in
   another unit (pure_a.c): the compiler calls it once for the two calls of the source. */
static unsigned scale(unsigned x) __attribute__((noinline));

static unsigned scale(unsigned x)
{
    return x * x + 3;
}

unsigned twice_b(unsigned x)
{
    return scale(x) + scale(x);
}
