/* memcpy and memset as code that compares the pointer with the end of the block, built
 * without a source of its own: checked against the C library's contract.  No object ends
 * at the last address, so the comparison is right for every block a caller can pass.  The
 * mutant copies one byte too few. */
typedef __SIZE_TYPE__ size_t;

void *memcpy(void *dst, const void *src, size_t n)
{
    unsigned char *d = dst;
    const unsigned char *s = src;
#if MUTANT == 1
    unsigned char *e = d + n - 1;
#else
    unsigned char *e = d + n;
#endif
    while (d < e)
        *d++ = *s++;
    return dst;
}

void *memset(void *dst, int c, size_t n)
{
    unsigned char *d = dst;
    unsigned char *e = d + n;
    while (d < e)
        *d++ = (unsigned char)c;
    return dst;
}
