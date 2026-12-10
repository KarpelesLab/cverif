/* f is constant time in s (marked by the test).  g returns the secret, or its truth where
   x + 1 does not exceed x: never where signed overflow is undefined, at INT_MAX under
   -fwrapv.  The build does not record which (no -g). */
int g(int x, int s)
{
    if (x + 1 > x) {
        return s;
    }
    return s != 0;
}

int f(int x, int s)
{
    return g(x, s) + 1;
}
