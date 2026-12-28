/* The other unit with a static object `count` and a static function `helper` (see a.c). */
#ifdef DISTINCT
static int count = 9;
#else
static int count;
#endif

static __attribute__((noinline)) int helper(int n)
{
#ifdef CHANGE_B
    count ^= n + 1;
#else
    count ^= n;
#endif
    return count - 7;
}

int other(int n)
{
    return helper(n) - helper(n + 2);
}

int main(void)
{
    return 0;
}
