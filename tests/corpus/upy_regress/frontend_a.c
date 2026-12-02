#include "frontend.h"

extern inline int twice(int x); /* this unit provides the external definition */

int halve(int x) {
    return x / 2;
}

struct span make_span(const uint8_t *data, size_t len) {
    struct span s = {data, len};
    return s;
}

int use_inlines_a(int x) {
    return twice(x) + halve(x);
}
