/* Minimal <stdint.h> for compilers that ship no C library headers (an arm-none-eabi-gcc without
 * newlib): GCC's own freestanding definitions.  Used only when this directory is on the include
 * path (CPATH); clang and cverif's own front end use the header that comes next. */
#ifndef CVERIF_TEST_STDINT_H
#define CVERIF_TEST_STDINT_H
#if defined(__clang__) || defined(__cverif__)
#include_next <stdint.h>
#else
#include <stdint-gcc.h>
#endif
#endif
