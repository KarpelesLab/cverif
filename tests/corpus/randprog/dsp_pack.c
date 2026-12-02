/* Halfword packing and byte-pair extension: clang compiles these to UXTB16, PKHBT and PKHTB on
 * Cortex-M4 (DSP extension), which cverif did not decode (random program seed 3036). */
#include <stdint.h>

uint32_t ub16(uint32_t x) { return x & 0x00ff00ffu; }
uint32_t ub16r(uint32_t x) { return (x >> 8) & 0x00ff00ffu; }
uint32_t sb16(uint32_t x) {
    return (uint32_t)(uint16_t)(int16_t)(int8_t)x | ((uint32_t)(uint16_t)(int16_t)(int8_t)(x >> 16) << 16);
}
uint32_t uab16(uint32_t a, uint32_t x) { return ((a + (x & 0xff)) & 0xffff) | (((a >> 16) + ((x >> 16) & 0xff)) << 16); }
uint32_t pk_bt(uint32_t a, uint32_t b) { return (a & 0xffffu) | (b << 16); }
uint32_t pk_bt8(uint32_t a, uint32_t b) { return (a & 0xffffu) | ((b << 8) & 0xffff0000u); }
uint32_t pk_tb(uint32_t a, uint32_t b) { return (a & 0xffff0000u) | ((uint32_t)((int32_t)b >> 16) & 0xffffu); }
uint32_t pk_tb32(uint32_t a, int32_t b) { return (a & 0xffff0000u) | (b < 0 ? 0xffffu : 0u); }
