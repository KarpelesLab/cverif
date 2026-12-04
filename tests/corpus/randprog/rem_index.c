/* Reduced from a random program (seed 2040): clang -O0 for Cortex-M0, which has no divide
 * instruction, indexes a local array with `x % 3u` computed by __aeabi_uidivmod and adds the
 * index to the aligned slot with OR.  cverif did not know that `x - 3 * (x / 3)` is below 3,
 * so it could not read the OR as an addition: the access was not seen as one to the frame. */
#include <stdint.h>

static const signed char g3[3] = {-1};
uint32_t g7 = 0xffff8000u;

static short pick(unsigned long long a3, uint64_t a2) {
    uint8_t l12[3] = {0xa1, 0xff};
    int8_t l13 = (int8_t)a3;
    if (a2 * 'a') {
        return (short)(l13 >= l12[(uint32_t)(l12[(uint32_t)(g3[g7 % 3u]) % 3u]) % 3u]);
    }
    return 0;
}

int caller(void) { return pick(2147483648ull, 0xff); }

uint8_t local_rem(uint32_t x) {
    uint8_t t[3] = {1, 2, 3};
    return t[x % 3u];
}

/* Seed 7 with clang 20 at -Oz: the slot of a halfword array is `sp | 2 * (x - 3 * (x / 3))`,
 * twice the remainder, which cverif did not bound either. */
short scaled_rem(short x, short v, int k) {
    short t[3] = {0x8a, 0, 0};
    t[(uint32_t)x % 3u] ^= v;
    return t[(uint32_t)k % 3u];
}
