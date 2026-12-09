/* A local aligned on 16 bytes, placed by rounding a stack address down at run time: the
 * function is verified once for each phase of the stack pointer's low bits.  The binaries
 * are `realign_below.S`. */
#include <stdint.h>

typedef struct {
    uint32_t x[10], y[10];
} pt;
extern void mul(pt *, const pt *);

uint32_t rb(const uint32_t *m)
{
    pt __attribute__((aligned(16))) R = {{0}};
    mul(&R, (const pt *)m);
    return R.x[0];
}
