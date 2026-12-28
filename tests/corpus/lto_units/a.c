/* One of two units of a link-time optimised link that both have a static object `count` and
   a static function `helper` (the other is b.c): the link renames them `count.lto_priv.N`
   and `helper.lto_priv.N`, numbered in no order of the units.

   DISTINCT: the two objects have different initial contents.
   CHANGE_A, CHANGE_A_VALUE: a source that is not the one the image was built from, in this
   unit only (the second gives `count` the initial value b.c's has). */
#if defined(DISTINCT) && defined(CHANGE_A_VALUE)
static int count = 9;
#elif defined(DISTINCT)
static int count = 5;
#else
static int count;
#endif

static __attribute__((noinline)) int helper(int n)
{
#ifdef CHANGE_A
    count += n + 1;
#else
    count += n;
#endif
    return count * 3;
}

int bump(int n)
{
    return helper(n) + helper(n + 1);
}
