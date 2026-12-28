/* A unit built with debug information: its own record names its compiler, and says that
   `word_t` is a `long`. */
#if defined(AS_INT)
typedef unsigned int word_t;
#elif defined(AS_SHORT)
typedef unsigned short word_t;
#else
typedef unsigned long word_t;
#endif

word_t twice(word_t x)
{
    return x * 2;
}

/* `long` and `int` are two types: a compiler may keep `*p` across the store to `*q`. */
long keeps(long *p, int *q)
{
    *p = 1;
    *q = 2;
    return *p;
}

int main(void)
{
    return 0;
}
