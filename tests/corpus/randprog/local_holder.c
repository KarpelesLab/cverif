/* Reduced from a random program (seed 3025): the address of a static is taken only into a
 * local pointer that is used to access it and goes nowhere else, so no pointer from outside can
 * point to the static, and the compilers keep a value read through a parameter across stores
 * through the local.  cverif let the parameter point into the static and reported a mismatch. */
#include <stdint.h>

struct state {
    uint32_t count;
    uint16_t flags;
};

static struct state st;

uint32_t bump(const uint32_t *limit, uint32_t v) {
    uint32_t before = *limit;
    struct state *s = &st;
    s->count = v;
    s->flags = (uint16_t)(v >> 16);
    return before - *limit;
}

uint32_t peek(void) { return st.count + st.flags; }
