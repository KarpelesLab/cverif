/* A user of the library routines of wrap_lib.c. */
typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);

void copy(char *d, const char *s, size_t n)
{
    memcpy(d, s, n);
}

void clear(char *d, size_t n)
{
    memset(d, 0, n);
}
