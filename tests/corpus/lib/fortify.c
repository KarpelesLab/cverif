/* A fortified copy (what <string.h> makes of memcpy under _FORTIFY_SOURCE) into a static
   and into a local, and the program's own memcpy and __memcpy_chk (as MicroPython's
   shared/libc/string0.c has them).  EVIL: __memcpy_chk also stores to `g`; SMALL: the caller
   passes a size smaller than its destination, so the routine refuses a call the source makes;
   CALLER_ONLY: the routines are not in the unit. */
typedef unsigned int size_t;
char buf[16];
int g;
#ifndef CALLER_ONLY
void *memcpy(void *d, const void *s, size_t n) {
  char *p = d;
  const char *q = s;
  while (n--)
    *p++ = *q++;
  return d;
}
void *__memcpy_chk(void *d, const void *s, size_t n, size_t sz) {
#ifdef EVIL
  g = 1;
#endif
  if (n > sz)
    return 0;
  return memcpy(d, s, n);
}
#endif
void put(const char *s, size_t n) {
#ifdef SMALL
  __builtin___memcpy_chk(buf, s, n, 8);
#else
  __builtin___memcpy_chk(buf, s, n, __builtin_object_size(buf, 0));
#endif
}
int local(const char *s, size_t n) {
  char t[12];
  __builtin___memcpy_chk(t, s, n, __builtin_object_size(t, 0));
  return t[0] + t[11];
}
void _start(void) { for (;;) {} }
