/* Trezor's rng_fill_buffer (Safe 3 bootloader): a count going down by four from a size
 * while it is at least four, which the binary keeps as a pointer walking up to the start
 * plus the size rounded down to a multiple of four (`p != buf + (n & ~3)`).  The two exits
 * agree only for counts whose low two bits are the size's.  The mutants leave the loop
 * early (or skip a word) for one count past what bounded exploration reaches. */
#include <stddef.h>
#include <stdint.h>
#include <string.h>

uint32_t rng_get_u32(void);
void flag(int);

void rng_fill_buffer(void *buffer, size_t buffer_size)
{
    uint32_t *dst = (uint32_t *)buffer;
    size_t remaining = buffer_size;
#if MUTANT == 1
    while (remaining >= 4 && remaining != 1000006) {
#elif MUTANT == 2
    while (remaining > 3 && (remaining & 0xfff00000) != 0x400000) {
#else
    while (remaining >= sizeof(uint32_t)) {
#endif
        *dst++ = rng_get_u32();
        remaining -= sizeof(uint32_t);
#if MUTANT == 3
        if (remaining == 1000005)
            dst++;
#endif
    }
    if (remaining > 0) {
        uint32_t r = rng_get_u32();
        memcpy(dst, &r, remaining);
    }
    flag(0);
}
