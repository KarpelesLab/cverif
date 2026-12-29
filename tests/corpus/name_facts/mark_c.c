/* A static function marked constant time for its first parameter.  mark_d.c calls the
   function of external linkage of the same name, which is another function and carries no
   mark (mark_e.c defines it; its source is not given to cverif). */
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static CT NI uint32_t mix(SECRET uint32_t k, uint32_t n)
{
    return k ^ n;
}

uint32_t use_c(uint32_t k, uint32_t n)
{
    return mix(k, n);
}
