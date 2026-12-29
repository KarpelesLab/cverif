/* The built-ins that pass a value on with a hint have a prototype: `long
   __builtin_expect(long, long)`, `void *__builtin_assume_aligned(const void *, ...)`.  The
   value is converted as an argument is, and the result has the prototype's type.  WRONG, for
   the binary alone: what is computed where the value keeps the type it had. */
#ifdef WRONG
int negative(unsigned u)
{
    (void)u;
    return 0;
}
int nonzero(unsigned long long v)
{
    return v != 0;
}
int probably(unsigned u)
{
    (void)u;
    return 0;
}
void *after(int *p)
{
    return p + 1;
}
unsigned size(short s)
{
    (void)s;
    return 2;
}
#else
int negative(unsigned u)
{
    return __builtin_expect(u, 0) < 0;
}
int nonzero(unsigned long long v)
{
    return __builtin_expect(v, 0) != 0;
}
int probably(unsigned u)
{
    return __builtin_expect_with_probability(u, 0, 0.5) < 0;
}
void *after(int *p)
{
    return __builtin_assume_aligned(p, 4) + 1;
}
unsigned size(short s)
{
    return sizeof(__builtin_expect(s, 0));
}
#endif

/* The type itself. */
int type(int x)
{
    return _Generic(__builtin_expect(x, 0), long: 1, int: 2, default: 3);
}

/* The usual use: the value of a condition. */
int usual(int x, int y)
{
    if (__builtin_expect(x < y, 1))
        return x;
    return y;
}

int main(void)
{
    return 0;
}
