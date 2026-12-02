#include "board.h"

static const uint8_t crc_table[16] = {0x00, 0x07, 0x0e, 0x09, 0x1c, 0x1b, 0x12, 0x15,
                                      0x38, 0x3f, 0x36, 0x31, 0x24, 0x23, 0x2a, 0x2d};

uint8_t crc8_byte(uint8_t crc, uint8_t b) {
    crc ^= b;
    crc = (uint8_t)(crc << 4) ^ crc_table[crc >> 4];
#if MUTANT == 1
    crc = (uint8_t)(crc << 4) ^ crc_table[crc >> 5];
#else
    crc = (uint8_t)(crc << 4) ^ crc_table[crc >> 4];
#endif
    return crc;
}

uint8_t crc8(const uint8_t *p, unsigned n) {
    uint8_t crc = 0;
    while (n--)
        crc = crc8_byte(crc, *p++);
    return crc;
}
