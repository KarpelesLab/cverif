/* Reduced from a random program (seed 8): statics that are only ever written are deleted by the
 * compiler, so the object file has no symbol for them.  cverif could not locate them and gave
 * up on every function storing to one. */
#include <stdint.h>

static uint32_t debug_count;
static uint16_t last_value[4];

int32_t process(int32_t x, unsigned i) {
    static uint8_t calls = 7;
    debug_count++;
    calls = (uint8_t)(calls + 1u);
    last_value[i & 3] = (uint16_t)x;
    {
        uint8_t *p = &calls;
        *p = 1;
    }
    return x + 1;
}
