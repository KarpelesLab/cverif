/* A built-in or a fallback, as the compiler answers __has_builtin, __has_attribute and
   __has_extension.  Each fallback means something else than the built-in path, so a
   binary of the path the compiler did not take is a difference.  (Guarded as newlib's
   <sys/cdefs.h> and MicroPython's py/misc.h guard them.) */
#ifndef __has_builtin
#define __has_builtin(x) 0
#endif
#ifndef __has_attribute
#define __has_attribute(x) 0
#endif
#ifndef __has_extension
#define __has_extension(x) 0
#endif

unsigned bits(unsigned x) {
#if __has_builtin(__builtin_popcount)
  return __builtin_popcount(x);
#else
  return x & 1;
#endif
}

#define HAVE_BSWAP __has_builtin(__builtin_bswap32)
unsigned swap(unsigned x) {
#if HAVE_BSWAP
  return __builtin_bswap32(x);
#else
  return x;
#endif
}

unsigned clamp(unsigned x) {
#if __has_attribute(__always_inline__) && __has_extension(c_static_assert)
  return x > 100 ? 100 : x;
#else
  return x;
#endif
}

int known(void) {
#if __has_builtin(__builtin_popcount) || __has_builtin(__builtin_not_a_builtin)
  return 1;
#else
  return 2;
#endif
}
