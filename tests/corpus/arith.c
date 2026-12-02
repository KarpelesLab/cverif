/* Straight-line arithmetic and simple conditionals. */
#include <stdint.h>

int add(int a, int b) { return a + b; }
int sub3(int a, int b, int c) { return a - b - c; }
unsigned mul_add(unsigned a, unsigned b, unsigned c) { return a * b + c; }
int negate(int a) { return -a; }
unsigned bits(unsigned a, unsigned b) { return (a & b) | (a ^ ~b); }
unsigned shifts(unsigned a) { return (a << 3) ^ (a >> 5); }
int sar(int a) { return a >> 7; }
unsigned var_shift(unsigned a, unsigned n) { return a << (n & 31); }
unsigned rotl(unsigned x, unsigned n) { n &= 31; return (x << n) | (x >> ((32 - n) & 31)); }

int max(int a, int b) { return a > b ? a : b; }
unsigned umin(unsigned a, unsigned b) { return a < b ? a : b; }
int abs_val(int x) { return x < 0 ? -x : x; }
int clamp(int x, int lo, int hi) {
    if (x < lo) return lo;
    if (x > hi) return hi;
    return x;
}
int sign(int x) { return (x > 0) - (x < 0); }
int is_zero(int x) { return !x; }
int both(int a, int b) { return a && b; }
int either(int a, int b) { return a || b; }

uint8_t low_byte(uint32_t x) { return (uint8_t)x; }
int8_t signed_byte(int x) { return (int8_t)x; }
int widen_s8(int8_t x) { return x; }
unsigned widen_u16(uint16_t x) { return x + 1u; }
int16_t add16(int16_t a, int16_t b) { return (int16_t)(a + b); }
unsigned char sat_add8(unsigned char a, unsigned char b) {
    unsigned s = a + b;
    return s > 255 ? 255 : s;
}

uint64_t add64(uint64_t a, uint64_t b) { return a + b; }
uint64_t mul32x32(uint32_t a, uint32_t b) { return (uint64_t)a * b; }
int64_t neg64(int64_t a) { return -a; }
uint32_t hi32(uint64_t a) { return a >> 32; }
int cmp64(int64_t a, int64_t b) { return a < b; }

unsigned udiv(unsigned a, unsigned b) { return b ? a / b : 0; }
int sdiv(int a, int b) { return (b != 0 && !(a == (-2147483647 - 1) && b == -1)) ? a / b : 0; }
unsigned umod(unsigned a, unsigned b) { return b ? a % b : a; }
unsigned div10(unsigned a) { return a / 10; }
int sdiv8(int a) { return a / 8; }
unsigned mod16(unsigned a) { return a % 16; }

unsigned bswap(unsigned x) {
    return (x >> 24) | ((x >> 8) & 0xff00) | ((x << 8) & 0xff0000) | (x << 24);
}
unsigned field(unsigned x) { return (x >> 5) & 0x3f; }
int parity8(unsigned x) {
    x ^= x >> 4;
    x ^= x >> 2;
    x ^= x >> 1;
    return x & 1;
}

/* Division by constants: compiled to multiplications by magic reciprocals. */
unsigned div3(unsigned a) { return a / 3; }
unsigned div7(unsigned a) { return a / 7; }
unsigned div100(unsigned a) { return a / 100; }
unsigned div641(unsigned a) { return a / 641; }
unsigned mod10(unsigned a) { return a % 10; }
unsigned mod7(unsigned a) { return a % 7; }
int sdiv10(int a) { return a / 10; }
int sdiv7(int a) { return a / 7; }
int sdivm5(int a) { return a / -5; }
int smod10(int a) { return a % 10; }
unsigned char div10_u8(unsigned char a) { return a / 10; }
unsigned short div10_u16(unsigned short a) { return a / 10; }
int digit_sum3(unsigned a) { return a % 10 + a / 10 % 10 + a / 100 % 10; }
