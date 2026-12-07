/* An object read through an ordinary lvalue and stored to through a volatile one (#82), as
   flash-programming code does: check a cell, write it through a volatile pointer, read it
   back.  The ordinary reads are ordinary memory: the object is not defined volatile (an
   ordinary access to one that is would be undefined, C11 6.7.3p6). */
#include <stdint.h>

int check_then_write(uint8_t *a, uint8_t d)
{
    if ((*a & d) != d) {
        return 0;
    }
    *(volatile uint8_t *)a = d;
    return 1;
}

int write_then_check(uint8_t *a, uint8_t d)
{
    *(volatile uint8_t *)a = d;
    if (*a != d) {
        return 0;
    }
    return 1;
}

int write_word(uint8_t *base, int i, uint32_t d)
{
    uint32_t *a = (uint32_t *)(base + 4 * i);
    if ((*a & d) != d) {
        return 0;
    }
    *(volatile uint32_t *)a = d;
    if (*a != d) {
        return 0;
    }
    return 1;
}

/* Trezor One's legacy/flash.c, with the programming call between the check and the store. */
void svc_flash_program(uint32_t size);

int flash_write_byte(uint8_t *base, uint32_t offset, uint8_t data)
{
    uint8_t *address = base + offset;
    if ((*address & data) != data) {
        return 0;
    }
    svc_flash_program(1);
    *(volatile uint8_t *)address = data;
    if (*address != data) {
        return 0;
    }
    return 1;
}

/* Only volatile accesses: nothing says the object is ordinary memory. */
void twice(uint8_t *a, uint8_t d)
{
    *(volatile uint8_t *)a = d;
    *(volatile uint8_t *)a = d + 1;
}
