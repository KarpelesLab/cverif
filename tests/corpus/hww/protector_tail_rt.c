/* What protector_tail.c calls, without source in the proofs. */
#include <stddef.h>
#include <stdint.h>
void poll(uint32_t *p) { *p = 1; }
void bus_close(uint32_t bus) { (void)bus; }
void power_down(void) {}
void fill(uint8_t *buf, size_t n) { while (n--) buf[n] = (uint8_t)n; }
void report(uint32_t v) { (void)v; }
void *memset(void *d, int c, size_t n)
{
    unsigned char *p = d;
    while (n--)
        *p++ = (unsigned char)c;
    return d;
}
void dev_deinit(void);
void notify(uint32_t *p, uint32_t i);
void forward(uint32_t v);
void dev_reset(void);
void _start(void)
{
    dev_deinit();
    uint32_t w[2] = {1, 2};
    notify(w, 1);
    forward(2);
    dev_reset();
    for (;;)
        ;
}
