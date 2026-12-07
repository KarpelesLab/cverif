/* Constant-time verification corpus (tests/ct.rs, `header_static_*`, issue #78): a `static`
 * function defined in a header that two units include, kept out of line in one unit
 * (ct_units_a.c, called six times) and inlined in the other (ct_units_b.c).  The out-of-line
 * copy is checked for the secrets its caller gives it.
 *
 * LEAKY_PUT (a unit defines it before the include): the copy of that unit branches on the
 * value it stores. */
#include <stdint.h>

static inline void put(unsigned char *p, const uint32_t v)
{
    p[0] = (unsigned char)(v);
    p[1] = (unsigned char)(v >> 8);
    p[2] = (unsigned char)(v >> 16);
    p[3] = (unsigned char)(v >> 24);
#ifdef LEAKY_PUT
    if (v & 0x100) {
        __asm__ volatile("" ::: "memory");
        p[1] ^= 0x5a;
    }
#endif
}
