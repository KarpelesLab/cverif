/* Locals aligned on 16 bytes (ed25519-donna's ALIGN(16)) given to a callee too large to be
 * followed within the budget (curve25519_recip and curve25519_mul): comparing the calls as
 * calls needs the place of the locals, which depends on the stack pointer's low bits.  The
 * mutants pass the input where the source passes a local, and write the other local. */
#include <stdint.h>

typedef struct {
    uint32_t v[4];
} fe;

#define ROUND                \
    do {                     \
        t = x * x + y * w;   \
        x = y * y + z * t;   \
        y = z * z + w * x;   \
        z = w * w + t * y;   \
        w = t ^ (z >> 7);    \
    } while (0)
#define ROUND4 ROUND; ROUND; ROUND; ROUND
#define ROUND16 ROUND4; ROUND4; ROUND4; ROUND4

void __attribute__((noinline)) fe_mix(fe *r, const fe *a)
{
    uint32_t x = a->v[0], y = a->v[1], z = a->v[2], w = a->v[3], t;
    ROUND16;
    ROUND16;
    r->v[0] = x;
    r->v[1] = y;
    r->v[2] = z;
    r->v[3] = w;
}

void fe_pow(fe *out, const fe *z)
{
    fe __attribute__((aligned(16))) a, b;
    fe_mix(&a, z);
#if MUTANT == 1
    fe_mix(&b, z);
#elif MUTANT == 2
    fe_mix(&a, &a);
#else
    fe_mix(&b, &a);
#endif
    fe_mix(out, &b);
}
