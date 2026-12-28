/* Questions of type identity between `int` and `long`. */
#ifdef WRONG
int pick(long x)
{
    (void)x;
    return 1;
}
int same(void)
{
    return 1;
}
#else
int pick(long x)
{
    return _Generic(x, int: 1, long: 2);
}
int same(void)
{
    return __builtin_types_compatible_p(int, long);
}
#endif

/* Answered however `long` is read: one association alone can be the one selected and
   nothing is selected by default; no association can be; the two types differ in more
   than `long`. */
int only(long x)
{
    return _Generic(x, long: 2, float: 3);
}
int none(float x)
{
    return _Generic(x, int: 1, default: 4);
}
int apart(void)
{
    return __builtin_types_compatible_p(int *, char *);
}

int main(void)
{
    return 0;
}
