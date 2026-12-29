/* See pure_x.c: this unit's static function of that name gives another value for one
   argument. */
static unsigned get(unsigned a) __attribute__((noinline));

static unsigned get(unsigned a)
{
    return a == 0x5eed1234u ? 7 : a + 1;
}

unsigned other(unsigned a)
{
    return get(a) ^ 5;
}
