/* Code that chooses an implementation by the options of the build: optimisation, the
   standard and whether it is GNU C. */
int opt(int x)
{
#ifdef __OPTIMIZE__
    return x + 1;
#else
    return x - 1;
#endif
}

int std(int x)
{
#if __STDC_VERSION__ >= 201112L
    return x * 3;
#else
    return x * 5;
#endif
}

int strict(int x)
{
#ifdef __STRICT_ANSI__
    return x ^ 7;
#else
    return x ^ 9;
#endif
}
