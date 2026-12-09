/* What protector_piece.c calls, without source in the proofs. */
#include <stddef.h>
#include <stdint.h>
void wipe(void *p, size_t n) { if (n) ((volatile uint8_t *)p)[0] = 0; }
void ctx_update(void *c, const uint8_t *data) { *(uint8_t *)c = data[0]; }
void ctx_final(void *c, uint8_t *out) { out[0] = *(uint8_t *)c; }
void ctx_raw(uint8_t *out);
void ctx_raw_wiped(uint8_t *out);
void ctx_raw_last(void);
void ctx_raw_fatal(uint8_t *out);
void fatal(void)
{
    for (;;)
        ;
}
void _start(void)
{
    uint8_t out[4];
    ctx_raw(out);
    ctx_raw_wiped(out);
    ctx_raw_last();
    ctx_raw_fatal(out);
    for (;;)
        ;
}
