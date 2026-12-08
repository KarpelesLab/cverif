/* newlib's <sys/cdefs.h> in a C99 unit: where the compiler says it has no C11 static
   assertion but a C++ one, _Static_assert becomes a call of static_assert. */
#ifndef __has_extension
#define __has_extension(x) 0
#endif
#if !__has_extension(c_static_assert)
#if __has_extension(cxx_static_assert)
#define _Static_assert(x, y) static_assert(x, y)
#endif
#endif
