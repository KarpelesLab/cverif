/* f is constant time in s (marked by the test).  Whether the compiler has the builtin is
   not_sure: g is read both ways.  Read the first way, g divides by zero at INT_MAX (no run
   gets there); read the other way, it returns the truth of the secret there. */
int g(int x, int s)
{
#if !__has_builtin(__builtin_cverif_test_query)
    if (x == 0x7fffffff) {
        return s / (x - x);
    }
    return s;
#else
    if (x == 0x7fffffff) {
        return s != 0;
    }
    return s;
#endif
}

int f(int x, int s)
{
    return g(x, s) + 1;
}
