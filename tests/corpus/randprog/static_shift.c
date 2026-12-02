/* Reduced from a random program (seed 5015): a static only ever shifted right, from a
 * non-negative initial value, stays non-negative.  clang shifts it with a logical shift; cverif,
 * which let a shifted static hold anything at entry, reported a mismatch. */
#include <stdint.h>

_Bool f3(const char *a0, long long a1, uint8_t a2, _Bool a3) {
    static long long l30 = ((unsigned)16ll);
    l30 >>= ((a3 | ((_Bool)0x7fffffffffffff))) & 63;
    return (((int64_t)((uint64_t)((-62901197l)) + (uint64_t)(l30))) & ((*a0) != a2));
}
