/* What the firmware piece calls and no source is given for, and a second word for the
 * binary that checks something else than the guard. */
#include <stdint.h>

volatile uint32_t sink;
uint32_t other_guard;

void spi_send(uint32_t spi, uint16_t data)
{
    *(volatile uint32_t *)(spi + 0xc) = data;
}

void spi_block(const uint8_t *data, uint32_t len)
{
    while (len--)
        sink = *data++;
}

void usb_poll(void)
{
    sink++;
}

void draw(const char *text)
{
    sink = (uint8_t)text[0];
}

void wipe(void *p, uint32_t n)
{
    volatile uint8_t *q = p;
    while (n--)
        *q++ = 0;
}
