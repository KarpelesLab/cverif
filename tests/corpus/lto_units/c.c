/* b.c under names no other unit has: linked with a.c, every static of the image has a name
   of its own, after a `FILE` symbol without a name. */
static int total;

static __attribute__((noinline)) int assist(int n)
{
    total ^= n;
    return total - 7;
}

int other(int n)
{
    return assist(n) - assist(n + 2);
}

int main(void)
{
    return 0;
}
