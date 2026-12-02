/* Reduced from random programs (seeds 1 and 3): a static function that is only ever called
 * directly may be specialised to its callers.  clang propagates the ranges of the arguments
 * its callers pass (the overflow check of safe_add disappears) and returns garbage from a
 * function whose result no caller uses.  Checked on its own, such a function differs from its
 * source for inputs no caller passes; that is not a miscompilation. */
#include <stdint.h>

static __attribute__((noinline)) int32_t safe_add(int32_t a, int32_t b) {
    return ((b > 0 && a > 2147483647 - b) || (b < 0 && a < (-2147483647 - 1) - b)) ? a : a + b;
}

int32_t sum_bytes(uint8_t a, int8_t b) { return safe_add(a, b) + safe_add(b, 3); }

uint32_t g_side;

static __attribute__((noinline)) int32_t side_effect(uint32_t x) {
    g_side = x * 3u;
    return (int32_t)(g_side + 0x80000000u <= 1u);
}

void run_side(uint32_t x) {
    side_effect(x);
    side_effect(x + 1u);
}
