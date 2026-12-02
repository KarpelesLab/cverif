/* Reduced from a random program (seed 3012): clang -O0 addresses element 1 of an aligned local
 * array as `(sp - 16) | 2`.  The normaliser turned OR into addition when both operands were
 * terms with known zero bits, but not when one of them was a constant, so the store was not
 * seen as one to the frame ("the address of a local object escapes"). */
#include <stdint.h>

struct s0 {
    unsigned long long f0;
    unsigned int f1 : 1;
    _Bool f2;
};

struct s0 g1 = {0x7f, 0, 0x34};
static uint32_t g4[4][2] = {{0xd9a76504}, {254, 20309}, {15, 0x3509}, {0, 2147483647}};

unsigned char f1(const struct s0 *a0) {
    int16_t l15[2] = {32767, 1};
    struct s0 l16 = {1, 0, 127};
    l15[l16.f2 & 1] = (int16_t)((g4[l15[g1.f1 & 1] & 3][a0->f2 & 1] << 8) + (l16.f2 <= g1.f2));
    return (unsigned char)(((uint32_t)0x10 << (g1.f2 & 31)) + (uint32_t)l15[1]);
}
