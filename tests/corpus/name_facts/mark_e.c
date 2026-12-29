/* The function of external linkage that mark_d.c calls: it loads from an address made of
   its first argument.  Part of the image, not of the sources cverif is given. */
#include <stdint.h>

extern const uint8_t tab[16];

uint32_t mix(uint32_t k, uint32_t n)
{
    return tab[k & 15] + n;
}

const uint8_t tab[16] = {3, 1, 4, 1, 5, 9, 2, 6, 5, 3, 5, 8, 9, 7, 9, 3};
