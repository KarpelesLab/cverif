/* The two functions `oled_refresh` calls last, as a library has them: a store to a register
 * of the port.  Linked in, and in one run given as a source too (the callers then follow
 * them instead of comparing their calls). */
#include <stdint.h>

void gpio_set(uint32_t port, uint16_t pins)
{
    *(volatile uint32_t *)(port + 0x18) = pins;
}

void gpio_clear(uint32_t port, uint16_t pins)
{
    *(volatile uint32_t *)(port + 0x18) = (uint32_t)pins << 16;
}
