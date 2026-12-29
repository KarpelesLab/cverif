/* A unit built with debug information, and what a wrong compiler would have made of it
   (WRONG, for the binary alone): another width, another value, a store left out. */
typedef unsigned long word_t;

word_t width(word_t x)
{
#ifdef WRONG
    return (unsigned short)(x + 1);
#else
    return x + 1;
#endif
}

long value(long x)
{
#ifdef WRONG
    return x * 3;
#else
    return x * 2;
#endif
}

void stores(long *p, long *q)
{
    *p = 1;
#ifndef WRONG
    *q = 2;
#endif
}

int main(void)
{
    return 0;
}
