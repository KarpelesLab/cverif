/* A static function of a header, marked constant time: every unit that includes it has its
   own, and they all carry the same marks. */
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

static CT NI uint32_t blend(SECRET uint32_t k, uint32_t n)
{
    return (k << 3) ^ n;
}
