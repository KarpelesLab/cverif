/* The program's own memcpy (see lib.c): built without -flto and without the built-ins. */
typedef __SIZE_TYPE__ size_t;
void *memcpy(void *d, const void *s, size_t n)
{
    char *p = d;
    const char *q = s;
    while (n--)
        *p++ = *q++;
    return d;
}
