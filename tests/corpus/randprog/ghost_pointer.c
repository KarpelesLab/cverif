/* Reduced from a random program (seed 2036): GCC deletes a static array that is only written,
 * through a constant pointer that it deletes too.  cverif placed the pointer at an address of
 * its own without being able to say what it holds, and the store through it went to arbitrary
 * memory: a false mismatch.  The pointer is now unlocated, and the result unsupported. */
#include <stdint.h>

static short g1[10] = {511, -1, 0x1b5f, 0x7fff, 0xaf, 52, -1, 0x80};
static char g4 = 127;
static short *const gp5 = &g1[8];

uint16_t f1(void) {
    for (int i = 0; i < 4; i++) {
        gp5[1] = (uint8_t)g4;
    }
    return (uint16_t)~63ll;
}
