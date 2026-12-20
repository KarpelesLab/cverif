/* Exercise refutation of a conditional fallback like newlib's <sys/cdefs.h>.
   Use two unknown queries here. In C the real __has_extension(cxx_static_assert)
   no longer leaves the fallback open on GCC or clang (#214). */
#ifndef __has_attribute
#define __has_attribute(x) 0
#endif
#if !__has_attribute(c_static_assert)
#if __has_attribute(cxx_static_assert)
#define _Static_assert(x, y) static_assert(x, y)
#endif
#endif
