/* Reduced from a random program (seed 1005): an access lies within one object, so a 4-byte
 * access through a pointer cannot touch a 2-byte array, and compilers keep the value read
 * through the pointer across a store to the array.  cverif let the access straddle the array
 * and reported a mismatch. */
#include <stdint.h>

uint8_t small[2];
uint16_t pair[2];

int32_t reload_word(int32_t *p, uint8_t v) {
    int32_t before = *p;
    small[v & 1] = v;
    return before - *p;
}

int64_t reload_wide(int64_t *p, uint16_t v) {
    int64_t before = *p;
    pair[v & 1] = v;
    return before - *p;
}
