/* Reduced from a random program (seed 4002): a static written only by name, with values that are
 * never negative (its initial value, a comparison, a byte from a peripheral), is never negative.
 * clang works that out across the module and computes a signed remainder of it as an unsigned
 * one; cverif let the static hold anything at entry and reported a mismatch. */
#include <stdint.h>

#define MMIO8(a) (*(volatile uint8_t *)(a))

extern long ext_10(unsigned short a0);

int f3(uint32_t a1, unsigned a2) {
    static long long l37 = 0x7fffffffl;
    a2 = (unsigned)(l37 % (int64_t)(-16U));
    ext_10(a2 == 7);
    l37 = (a2 <= a1);
    l37 = MMIO8(0x40f3e107u);
    return (int)a2;
}
