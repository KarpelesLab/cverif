/* Calls of C library functions that the image implements as tail-call thunks. */
typedef unsigned int size_t;
void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);

void explicit_bzero(void *, size_t);
void bzero(void *, size_t);
void use(void *);

struct s {
    int a[5];
};

void copy(void *d, const void *s, size_t n)
{
    memcpy(d, s, n);
}

void clear(void *d, size_t n)
{
#if MUTANT == 1
    memcpy(d, 0, n);
#else
    memset(d, 0, n);
#endif
}

void wipe(void *d, size_t n)
{
#if MUTANT == 2
    bzero(d, n);
#else
    explicit_bzero(d, n);
#endif
}

void zeroed(void)
{
    struct s x[1] = {0};
    use(x);
}

void _start(void)
{
}
