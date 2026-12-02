/* Reduced from a random program (seed 3044): a structure has no `short` member, so a `short`
 * read through a pointer cannot see a store to one of its bit-fields (C11 6.5p7), and GCC keeps
 * the value across the store.  cverif let the character member stand for any type, and
 * reported a mismatch. */
#include <stdint.h>

struct s0 {
    uint32_t f0;
    signed int f1 : 8;
    unsigned char f2;
    signed int f3 : 4;
    unsigned int f4 : 28;
};

struct s0 g2 = {1, 0x7f, 3, 1, 0};
int32_t scale = 3;

uint16_t f2(const short *a0, unsigned long long a1) {
    int l19 = *a0;
    g2.f3 *= (short)scale;
    if (g2.f4 >> (*a0 & 31)) {
        a1 -= l19;
    }
    return (uint16_t)(0x37l && ('0' * a1));
}
