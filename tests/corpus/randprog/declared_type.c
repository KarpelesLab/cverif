/* Reduced from a random program (seed 2010): an object declared as an array of bytes cannot be
 * accessed through an `unsigned int` lvalue (C11 6.5p7), so a byte stored into it does not
 * change a word read through a pointer, and GCC and clang keep the word across the store.
 * cverif only looked at the two lvalue types (a character store may alias anything) and
 * reported a mismatch. */
#include <stdint.h>

uint8_t bytes[5];
uint32_t words[4];
static uint32_t *const wp = &words[2];

uint32_t word_after_byte_store(long long a0, int a1, unsigned *p) {
    {
        uint8_t *q = &bytes[0];
        *q = (p[1] != 7u);
    }
    wp[p[1] & 1] = 0xbf5d227cu;
    return (uint32_t)a0 + (uint32_t)a1;
}
