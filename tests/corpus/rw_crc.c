/* Checksums: bitwise and table-driven CRCs, Fletcher, Internet checksum. */
#include "rw_common.h"

uint8_t crc8_update(uint8_t crc, uint8_t data) {
    crc ^= data;
    for (int i = 0; i < 8; i++)
        crc = (crc & 0x80) ? (uint8_t)((crc << 1) ^ 0x07) : (uint8_t)(crc << 1);
    return crc;
}

uint16_t crc16_ccitt_update(uint16_t crc, uint8_t data) {
    crc ^= (uint16_t)data << 8;
    for (int i = 0; i < 8; i++) {
        if (crc & 0x8000)
            crc = (uint16_t)((crc << 1) ^ 0x1021);
        else
            crc <<= 1;
    }
    return crc;
}

/* The classic four-line variant without a loop. */
uint16_t crc16_ccitt_fast(uint16_t crc, uint8_t data) {
    crc = (uint16_t)((crc >> 8) | (crc << 8));
    crc ^= data;
    crc ^= (crc & 0xff) >> 4;
    crc ^= (uint16_t)(crc << 12);
    crc ^= (uint16_t)((crc & 0xff) << 5);
    return crc;
}

uint32_t crc32_update_bitwise(uint32_t crc, uint8_t data) {
    crc ^= data;
    for (unsigned i = 0; i < 8; i++)
        crc = (crc >> 1) ^ (0xedb88320u & -(crc & 1));
    return crc;
}

/* Nibble table: 16 entries, a common size/speed trade-off on small parts. */
static const uint32_t crc32_nibble[16] = {
    0x00000000, 0x1db71064, 0x3b6e20c8, 0x26d930ac, 0x76dc4190, 0x6b6b51f4, 0x4db26158, 0x5005713c,
    0xedb88320, 0xf00f9344, 0xd6d6a3e8, 0xcb61b38c, 0x9b64c2b0, 0x86d3d2d4, 0xa00ae278, 0xbdbdf21c,
};

uint32_t crc32_update(uint32_t crc, uint8_t data) {
    crc ^= data;
    crc = (crc >> 4) ^ crc32_nibble[crc & 15];
    crc = (crc >> 4) ^ crc32_nibble[crc & 15];
    return crc;
}

uint32_t crc32_4(const uint8_t p[4]) {
    uint32_t crc = 0xffffffffu;
    for (unsigned i = 0; i < 4; i++)
        crc = crc32_update(crc, p[i]);
    return ~crc;
}

uint32_t crc32_buf(const uint8_t *p, size_t n) {
    uint32_t crc = 0xffffffffu;
    while (n--)
        crc = crc32_update(crc, *p++);
    return ~crc;
}

static const uint8_t crc8_table[16] = {0x00, 0x07, 0x0e, 0x09, 0x1c, 0x1b, 0x12, 0x15,
                                       0x38, 0x3f, 0x36, 0x31, 0x24, 0x23, 0x2a, 0x2d};
uint8_t crc8_nibble(uint8_t crc, uint8_t data) {
    crc ^= data;
    crc = (uint8_t)((crc << 4) ^ crc8_table[crc >> 4]);
    crc = (uint8_t)((crc << 4) ^ crc8_table[crc >> 4]);
    return crc;
}

/* One Fletcher-16 step on the packed (b << 8 | a) state. */
uint16_t fletcher16_step(uint16_t state, uint8_t data) {
    unsigned a = state & 0xff, b = state >> 8;
    a = (a + data) % 255;
    b = (b + a) % 255;
    return (uint16_t)(b << 8 | a);
}

/* One's-complement sum of four 16-bit big-endian words (IP header style). */
uint16_t inet_checksum8(const uint8_t p[8]) {
    uint32_t sum = 0;
    for (unsigned i = 0; i < 8; i += 2)
        sum += (uint32_t)p[i] << 8 | p[i + 1];
    sum = (sum & 0xffff) + (sum >> 16);
    sum = (sum & 0xffff) + (sum >> 16);
    return (uint16_t)~sum;
}

uint8_t xor_checksum(const uint8_t *p, unsigned n) {
    uint8_t x = 0;
    for (unsigned i = 0; i < n; i++)
        x ^= p[i];
    return x;
}

uint8_t parity8(uint8_t v) {
    v ^= v >> 4;
    v ^= v >> 2;
    v ^= v >> 1;
    return v & 1;
}

uint8_t luhn_digit(uint8_t d, bool dbl) {
    d %= 10;
    if (dbl) {
        d *= 2;
        if (d > 9)
            d -= 9;
    }
    return d;
}
