/* Reduced from a random program (seed 5005): the address of g3 appears only in the initialiser
 * of gp9, a static pointer that get only dereferences and that only peek, which nothing calls
 * (a static function the compiler removes when optimising), reads as a value.  Nothing can obtain
 * the address, so no argument points into g3; GCC places g3, never written, in .rodata and reads
 * it before the store through a0.  cverif counted g3 as escaping and reported a mismatch for
 * a0 == &g3[2]. */
#include <stdint.h>

static int64_t g2[2];
static unsigned long long g3[3] = {0xf3c8, 0x15b3U};
static unsigned long long *const gp9 = &g3[2];

static unsigned long long *peek(void) { return gp9; }

unsigned long long get(unsigned i) { return *gp9 + gp9[-(int)(i & 1)]; }

long f4(unsigned long long *a0, char a1, signed char a2) {
    int64_t *p41 = &g2[1];
    (*a0) = ((unsigned long)' ');
    (*p41) = ((uint64_t)g3[(uint32_t)((*p41)) % 3u]);
    return a1;
}
