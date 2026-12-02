/* Shared by frontend_a.c and frontend_b.c: definitions a header may hold. */
#ifndef FRONTEND_H
#define FRONTEND_H

#include <stddef.h>
#include <stdint.h>

/* C99 inline definition: every unit that includes it has its own. */
inline int twice(int x) {
    return 2 * x;
}

/* GNU inline-only definition of a function that also exists externally. */
int halve(int x);
extern inline __attribute__((always_inline, gnu_inline)) int halve(int x) {
    return x / 2;
}

struct span {
    const uint8_t *data;
    size_t len;
};

struct span make_span(const uint8_t *data, size_t len);

/* A structure whose last member is a flexible array, initialised statically. */
struct table {
    uint16_t count;
    uint16_t first;
    uint8_t cells[];
};

#define PICK(a, b, c) ((a) + (b) + (c))

#endif
