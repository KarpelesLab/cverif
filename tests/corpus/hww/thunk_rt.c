/* What a Rust image links in: compiler_builtins' routines, under mangled names. */
typedef unsigned int size_t;

void *_RNvCs5QaQ_17compiler_builtins3mem6memcpy(void *d, const void *s, size_t n)
{
    char *dd = d;
    const char *ss = s;
    while (n--)
        *dd++ = *ss++;
    return d;
}

void *_RNvCs5QaQ_17compiler_builtins3mem6memset(void *d, int c, size_t n)
{
    char *dd = d;
    while (n--)
        *dd++ = (char)c;
    return d;
}

void use(void *p)
{
    (void)p;
}
