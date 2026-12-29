/* A static function whose source writes no memory, called once, and then a function of
   another unit (pure_y.c) that calls its own static function of the same name, with the
   same argument on one path: two functions, two values. */
static unsigned get(unsigned a) __attribute__((noinline));

static unsigned get(unsigned a)
{
    return a + 1;
}

unsigned other(unsigned a);

unsigned top(unsigned a, unsigned c)
{
    unsigned r = get(a);
    if (c)
        return r + other(a);
    return r + other(a + 1);
}
