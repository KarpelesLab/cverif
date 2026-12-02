/* Reduced from a random program (seed 2028): a constant pointer to a constant table, both
 * folded away by clang.  The table's address is taken (by the pointer), so cverif did not give
 * it contents of its own, the pointer had none either, and a read through it was a read of
 * unknown memory.  `g4` is defined in another translation unit. */
#include <stdint.h>

unsigned short g1[10] = {56548, 163, 31, 0x7fff, 65535};
const int g2[8][2] = {{65535, 255}, {0x598d}, {0xf6, -1}, {0xe924, 1}, {11504, 240}, {0, 32767}, {32767}, {-1}};
static const unsigned char g3[2] = {0, 0};
extern int32_t g4;
static const unsigned char g5[2] = {0x26, 0x7f};
static const unsigned char *const gp6 = &g3[1];

static int32_t sub_sat(int32_t a, int32_t b) {
    return ((b < 0 && a > 2147483647 + b) || (b > 0 && a < (-2147483647 - 1) + b)) ? a : a - b;
}

void f1(void) { g4 = *gp6; }

void f2(uint16_t a0) {
    int32_t l18[8] = {0, 0x7fffffff};
    {
        unsigned char *p20 = (unsigned char *)&g4;
        p20[(g2[(l18[a0 & 7]) & 7][a0 & 1]) & 3] = sub_sat(g1[(uint32_t)(g5[1]) % 10u], l18[a0 & 7]);
    }
    f1();
}
