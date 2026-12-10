/* f is constant time in s (marked by the test).  g returns the secret, or hands it to h
   where x + 1 does not exceed x: never where signed overflow is undefined, at INT_MAX under
   -fwrapv.  The build does not record which (no -g).  h branches on what it is given. */
__attribute__((noinline)) int h(int s)
{
    if (s) {
        __asm__ volatile("nop");
        return 1;
    }
    return 0;
}

int g(int x, int s)
{
    if (x + 1 > x) {
        return s;
    }
    return h(s);
}

int f(int x, int s)
{
    return g(x, s) + 1;
}
