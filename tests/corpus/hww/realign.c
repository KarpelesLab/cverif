/* Locals aligned on more than the 8 bytes the procedure call standard keeps the stack
 * pointer to (ed25519-donna's ALIGN(16)): the compilers round a stack address down at run
 * time to place them.  The mutant fills another value. */
#include <stdint.h>

typedef __SIZE_TYPE__ size_t;
void *memcpy(void *, const void *, size_t);
extern void explicit_bzero(void *, size_t);

typedef struct {
    uint32_t x[10], y[10];
} pt;
extern void mul(pt *, const pt *);

void sign(const uint8_t *m, uint8_t *out)
{
#if MUTANT == 1
    pt __attribute__((aligned(16))) R = {{1}};
#else
    pt __attribute__((aligned(16))) R = {0};
#endif
    uint8_t h[32];
    explicit_bzero(h, sizeof h);
    mul(&R, (const pt *)m);
    memcpy(out, &R, 32);
    explicit_bzero(&R, sizeof R);
}

void sign32(const uint8_t *m, uint8_t *out)
{
    pt __attribute__((aligned(32))) A = {0};
    pt __attribute__((aligned(16))) B = {0};
    mul(&A, (const pt *)m);
    mul(&B, &A);
    memcpy(out, &B, 32);
    explicit_bzero(&A, sizeof A);
}
