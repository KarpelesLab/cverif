/* Reduced from a random program (seed 1008): clang -O0 computes the address of an element of a
 * local array as `(sp - k) | index` when it knows the slot is aligned.  cverif did not use the
 * alignment of the stack pointer to see that this is `sp - k + index`, and took the store for
 * one outside the frame ("the address of a local object escapes"). */
#include <stdint.h>

struct rec {
    int64_t wide;
    int8_t bytes[3];
    signed char tail;
};

struct rec g_rec = {0xce, {0}, 7};

int store_elem(int x) {
    struct rec l = g_rec;
    l.bytes[(uint32_t)(x & 1) % 3u] = 5;
    return l.bytes[0] + l.bytes[1] + l.tail;
}

int store_byte(unsigned i, uint8_t v) {
    uint8_t buf[8] = {1, 2, 3};
    buf[i & 7] = v;
    return buf[0] + buf[(i + 1) & 7];
}
