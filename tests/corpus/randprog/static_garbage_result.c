/* Reduced from a random program (seed 2023): the result of a static function is used by no
 * caller, and clang leaves the address of a stack slot in r0.  Checked on its own the function
 * was unsupported ("the address of a local object escapes"); it is verified through its caller
 * and inconclusive on its own, like any static function specialised to its callers. */
#include <stdint.h>

short g3 = -1;
long g5[2];
int32_t g6;

static __attribute__((noinline)) int32_t f0(uint32_t a0, signed char a1) {
    int16_t l12[2] = {0x7565, 0};
    uint32_t l13[2] = {0x7fffffff, 226};
    if (l12[1]) {
        l12[(l13[(l12[(l13[a0 & 1]) & 1]) & 1]) & 1] = (int16_t)l13[0];
        g6 = (int32_t)(((uint32_t)2147483648u) - ((uint32_t)g3 << 14));
    }
    return (int32_t)(l13[a1 & 1] >> 3);
}

short f1(int32_t *a0) {
    static unsigned long l15 = 0xdbb0bef2;
    unsigned l16 = (unsigned)g3;
    if (l15) {
        unsigned char v20 = ((~g6) || 1);
        f0((uint32_t)-511, (signed char)('~' && v20));
    }
    return (short)((((uint32_t)g6 == 0) ? (uint32_t)(l15 + l15) : ((uint32_t)(l15 + l15) % (uint32_t)g6))
                       ? (g5[1] == *a0)
                       : (l16 - 1ul));
}
