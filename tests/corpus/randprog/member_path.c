/* Reduced from a random program (seed 3043): `a1->f1` implies a `struct s0` at a1, and that
 * structure has no `unsigned long` member, so a store through an `unsigned long *` does not
 * change it, even though the member read is a character.  GCC and clang load it once before
 * the loop; cverif let the character member alias anything and reported a mismatch. */
#include <stdint.h>

struct s0 {
    signed char f1;
    unsigned int f2 : 14;
};

unsigned char g3 = 0x4e;

uint32_t f5(unsigned long *a0, struct s0 *a1) {
    for (int i = 0; i < 4; i++) {
        a0[((uint8_t)a1->f1) & 1] = 0xd0 ^ (((*a0) >> (g3 & 31)) == 0x25c0u);
    }
    return g3;
}
