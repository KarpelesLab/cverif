/* Issue #259: an external function that a link-time optimised link compiles for what its
   callers pass.  Every call passes the address of an object for `dst` and the size of that
   object for `dst_len`, so GCC drops the tests of both.

   UNCHECKED: what such a link makes of it, written out: the binary of a build with it is
   the source's for the callers' arguments, whatever the compiler does with -flto;
   WRONG: another function, which differs for the arguments the callers pass too;
   WRONG32: one that differs for one of the two lengths the callers pass, and for no other. */
typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);

#ifdef WRONG
#define ROOM 2
#else
#define ROOM 1
#endif

__attribute__((noinline)) int copy(char *dst, size_t dst_len, const char *src, size_t src_len)
{
#ifdef UNCHECKED
    if (src == 0) {
        return -1;
    }
#else
    if (dst == 0 || src == 0 || dst_len == 0) {
        return -1;
    }
#endif
#ifdef WRONG32
    if (dst_len == 32) {
        return -2;
    }
#endif
    size_t n = src_len < dst_len - ROOM ? src_len : dst_len - ROOM;
    memcpy(dst, src, n);
    dst[n] = '\0';
    return (int)n;
}
