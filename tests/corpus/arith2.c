/* Arithmetic the way compilers rewrite it: division by constants, multiplication
 * decomposition, 64-bit carry chains and the usual bit tricks. */
#include <stdint.h>

typedef unsigned long long u64;
typedef long long s64;

/* ---- 32-bit division and modulo by constants ---- */
#define UDIV(n) unsigned ud##n(unsigned x) { return x / n; }
#define UMOD(n) unsigned um##n(unsigned x) { return x % n; }
#define SDIV(n) int sd##n(int x) { return x / n; }
#define SMOD(n) int sm##n(int x) { return x % n; }
#define SDIVN(n) int sdn##n(int x) { return x / -n; }
UDIV(2) UDIV(3) UDIV(5) UDIV(6) UDIV(7) UDIV(9) UDIV(11) UDIV(12) UDIV(13) UDIV(14) UDIV(15)
UDIV(17) UDIV(19) UDIV(21) UDIV(23) UDIV(24) UDIV(25) UDIV(27) UDIV(28) UDIV(31) UDIV(33) UDIV(37)
UDIV(41) UDIV(48) UDIV(49) UDIV(53) UDIV(60) UDIV(63) UDIV(64) UDIV(1000) UDIV(3600) UDIV(65535)
UDIV(65537) UDIV(1000000) UDIV(1000000007) UDIV(0x7fffffff) UDIV(0x80000001)
UMOD(3) UMOD(5) UMOD(7) UMOD(12) UMOD(60) UMOD(1000) UMOD(65521)
SDIV(2) SDIV(3) SDIV(4) SDIV(5) SDIV(6) SDIV(9) SDIV(11) SDIV(12) SDIV(13) SDIV(15) SDIV(16) SDIV(25)
SDIV(60) SDIV(100) SDIV(1000) SDIV(3600) SDIV(65536) SDIV(1000000007) SDIV(0x7fffffff)
SMOD(2) SMOD(3) SMOD(7) SMOD(16) SMOD(60) SMOD(1000)
SDIVN(1) SDIVN(2) SDIVN(3) SDIVN(7) SDIVN(10) SDIVN(16) SDIVN(1000)
int sd_intmin(int x) { return x / (-2147483647 - 1); }

unsigned char ud8_3(unsigned char x) { return x / 3; }
unsigned char ud8_7(unsigned char x) { return x / 7; }
unsigned char um8_10(unsigned char x) { return x % 10; }
unsigned short ud16_7(unsigned short x) { return x / 7; }
unsigned short ud16_1000(unsigned short x) { return x / 1000; }
unsigned short um16_10(unsigned short x) { return x % 10; }
signed char sd8_3(signed char x) { return x / 3; }
short sd16_7(short x) { return x / 7; }
short sm16_10(short x) { return x % 10; }

int divisible3(unsigned x) { return x % 3 == 0; }
int divisible10(unsigned x) { return x % 10 == 0; }
int divisible6s(int x) { return x % 6 == 0; }
int is_odd_s(int x) { return x % 2 != 0; }
int rem_is_1(unsigned x) { return x % 5 == 1; }

unsigned udiv_var(unsigned a, unsigned b) { return a / b; }
int sdiv_var(int a, int b) { return a / b; }
unsigned umod_var(unsigned a, unsigned b) { return a % b; }
int smod_var(int a, int b) { return a % b; }
unsigned divmod_sum(unsigned a, unsigned b) { return a / b + a % b; }

/* ---- exact division: pointer differences ---- */
struct s3 { char c[3]; };
struct s5 { char c[5]; };
struct s6 { short c[3]; };
struct s7 { char c[7]; };
struct s12 { int c[3]; };
struct s20 { int c[5]; };
struct s24 { int c[6]; };
int pd3(struct s3 *a, struct s3 *b) { return a - b; }
int pd5(struct s5 *a, struct s5 *b) { return a - b; }
int pd6(struct s6 *a, struct s6 *b) { return a - b; }
int pd7(struct s7 *a, struct s7 *b) { return a - b; }
int pd12(struct s12 *a, struct s12 *b) { return a - b; }
int pd20(struct s20 *a, struct s20 *b) { return a - b; }
int pd24(struct s24 *a, struct s24 *b) { return a - b; }

/* ---- 64-bit division by constants ---- */
u64 ud64_2(u64 x) { return x / 2; }
u64 ud64_3(u64 x) { return x / 3; }
u64 ud64_5(u64 x) { return x / 5; }
u64 ud64_10(u64 x) { return x / 10; }
u64 ud64_16(u64 x) { return x / 16; }
u64 um64_16(u64 x) { return x % 16; }
u64 ud64_pow32(u64 x) { return x / 0x100000000ull; }
s64 sd64_2(s64 x) { return x / 2; }
s64 sd64_8(s64 x) { return x / 8; }
s64 sm64_8(s64 x) { return x % 8; }
unsigned um64_3(u64 x) { return x % 3; }
unsigned um64_5(u64 x) { return x % 5; }
unsigned um64_10(u64 x) { return x % 10; }

/* ---- multiplication ---- */
#define MULC(n) unsigned mul##n(unsigned x) { return x * n; }
MULC(3) MULC(5) MULC(6) MULC(7) MULC(9) MULC(10) MULC(11) MULC(12) MULC(15) MULC(17) MULC(24) MULC(25)
MULC(31) MULC(33) MULC(60) MULC(63) MULC(100) MULC(127) MULC(255) MULC(257) MULC(1000) MULC(4095) MULC(65535)
int smul_neg7(int x) { return x * -7; }
int square(int y) { return y * y; }
int cube(int y) { return y * y * y; }
int poly(int x) { return 3 * x * x + 2 * x + 1; }
int dot2(int a, int b, int c, int d) { return a * b + c * d; }
s64 wmul(int a, int b) { return (s64)a * b; }
u64 uwmul(unsigned a, unsigned b) { return (u64)a * b; }
int mulhi(int a, int b) { return (int)(((s64)a * b) >> 32); }
unsigned umulhi(unsigned a, unsigned b) { return (unsigned)(((u64)a * b) >> 32); }
int q15_mul(short a, short b) { return (a * b) >> 15; }
int q31_mul(int a, int b) { return (int)(((s64)a * b) >> 31); }
short q15_sat(int v) { return v > 32767 ? 32767 : v < -32768 ? -32768 : (short)v; }
u64 mul64(u64 a, u64 b) { return a * b; }
u64 mul64_c(u64 a) { return a * 1000003ull; }
u64 mul64_32(u64 a, unsigned b) { return a * b; }
u64 mulhi64(u64 a, u64 b) {
    u64 al = (uint32_t)a, ah = a >> 32, bl = (uint32_t)b, bh = b >> 32;
    u64 t = al * bl;
    u64 u = ah * bl + (t >> 32);
    u64 v = al * bh + (uint32_t)u;
    return ah * bh + (u >> 32) + (v >> 32);
}
unsigned scale_u16(unsigned x) { return (x * 0xffffu) >> 16; }

/* ---- 64-bit carry chains ---- */
u64 add64(u64 a, u64 b) { return a + b; }
u64 sub64(u64 a, u64 b) { return a - b; }
s64 neg64(s64 a) { return -a; }
u64 inc64(u64 a) { return a + 1; }
u64 addc64(u64 a) { return a + 0x123456789abcdefull; }
int lt64(s64 a, s64 b) { return a < b; }
int ltu64(u64 a, u64 b) { return a < b; }
int le64(s64 a, s64 b) { return a <= b; }
int eq64(u64 a, u64 b) { return a == b; }
int is0_64(u64 a) { return a == 0; }
int sgn64(s64 a) { return (a > 0) - (a < 0); }
s64 abs64(s64 a) { return a < 0 ? -a : a; }
s64 max64(s64 a, s64 b) { return a > b ? a : b; }
u64 shl64(u64 a, unsigned n) { return a << (n & 63); }
u64 shr64(u64 a, unsigned n) { return a >> (n & 63); }
s64 sar64(s64 a, unsigned n) { return a >> (n & 63); }
u64 shl64_c(u64 a) { return a << 13; }
u64 shr64_c(u64 a) { return a >> 37; }
s64 sar64_c(s64 a) { return a >> 33; }
u64 rotl64_c(u64 a) { return (a << 7) | (a >> 57); }
s64 sext32_64(int a) { return a; }
u64 zext32_64(unsigned a) { return a; }
unsigned hi32(u64 a) { return a >> 32; }
u64 mk64(unsigned hi, unsigned lo) { return ((u64)hi << 32) | lo; }
u64 and64(u64 a, u64 b) { return (a & b) ^ (a | ~b); }

/* ---- bit tricks ---- */
unsigned popcnt_swar(unsigned x) {
    x = x - ((x >> 1) & 0x55555555u);
    x = (x & 0x33333333u) + ((x >> 2) & 0x33333333u);
    x = (x + (x >> 4)) & 0x0f0f0f0fu;
    return (x * 0x01010101u) >> 24;
}
int popcnt_builtin(unsigned x) { return __builtin_popcount(x); }
int popcnt8_loop(unsigned char x) {
    int n = 0;
    for (int i = 0; i < 8; i++)
        n += (x >> i) & 1;
    return n;
}
unsigned parity8(unsigned char x) {
    x ^= x >> 4;
    x ^= x >> 2;
    x ^= x >> 1;
    return x & 1;
}
int clz_builtin(unsigned x) { return x ? __builtin_clz(x) : 32; }
int ctz_builtin(unsigned x) { return x ? __builtin_ctz(x) : 32; }
int clz_bsearch(unsigned x) {
    int n = 0;
    if (x == 0)
        return 32;
    if (!(x & 0xffff0000u)) { n += 16; x <<= 16; }
    if (!(x & 0xff000000u)) { n += 8; x <<= 8; }
    if (!(x & 0xf0000000u)) { n += 4; x <<= 4; }
    if (!(x & 0xc0000000u)) { n += 2; x <<= 2; }
    if (!(x & 0x80000000u)) { n += 1; }
    return n;
}
static const unsigned char debruijn[32] = {0,  1,  28, 2,  29, 14, 24, 3, 30, 22, 20, 15, 25, 17, 4,  8,
                                           31, 27, 13, 23, 21, 19, 16, 7, 26, 12, 18, 6,  11, 5,  10, 9};
int ctz_debruijn(unsigned x) { return debruijn[((x & -x) * 0x077CB531u) >> 27]; }
unsigned bswap32(unsigned x) { return (x >> 24) | ((x >> 8) & 0xff00) | ((x << 8) & 0xff0000) | (x << 24); }
unsigned bswap_builtin(unsigned x) { return __builtin_bswap32(x); }
unsigned short bswap16(unsigned short x) { return (unsigned short)((x >> 8) | (x << 8)); }
int bswap16s(short x) { return (short)(((unsigned short)x >> 8) | ((unsigned short)x << 8)); }
unsigned bitrev8(unsigned char b) {
    b = (b & 0xF0) >> 4 | (b & 0x0F) << 4;
    b = (b & 0xCC) >> 2 | (b & 0x33) << 2;
    b = (b & 0xAA) >> 1 | (b & 0x55) << 1;
    return b;
}
unsigned bitrev32(unsigned x) {
    x = ((x >> 1) & 0x55555555u) | ((x & 0x55555555u) << 1);
    x = ((x >> 2) & 0x33333333u) | ((x & 0x33333333u) << 2);
    x = ((x >> 4) & 0x0f0f0f0fu) | ((x & 0x0f0f0f0fu) << 4);
    x = ((x >> 8) & 0x00ff00ffu) | ((x & 0x00ff00ffu) << 8);
    return (x >> 16) | (x << 16);
}
unsigned rotl(unsigned x, unsigned n) { return (x << (n & 31)) | (x >> ((32 - n) & 31)); }
unsigned rotr(unsigned x, unsigned n) { return (x >> (n & 31)) | (x << ((32 - n) & 31)); }
unsigned rotl_ub(unsigned x, unsigned n) { return (x << n) | (x >> (32 - n)); }
unsigned rotl5(unsigned x) { return (x << 5) | (x >> 27); }
int sext_idiom(unsigned x) { return (int)((x & 0xfff) ^ 0x800) - 0x800; }
int sext_shift(unsigned x) { return (int)(x << 20) >> 20; }
int abs_i(int x) { return x < 0 ? -x : x; }
unsigned abs_branchless(int x) { int m = x >> 31; return (unsigned)((x ^ m) - m); }
int min_i(int a, int b) { return a < b ? a : b; }
unsigned max_u(unsigned a, unsigned b) { return a > b ? a : b; }
int clamp_i(int x, int lo, int hi) { return x < lo ? lo : x > hi ? hi : x; }
int clamp_255(int x) { return x < 0 ? 0 : x > 255 ? 255 : x; }
int clamp_s8(int x) { return x < -128 ? -128 : x > 127 ? 127 : x; }
unsigned sat_add_u(unsigned a, unsigned b) { unsigned s = a + b; return s < a ? 0xffffffffu : s; }
unsigned sat_sub_u(unsigned a, unsigned b) { return a > b ? a - b : 0; }
int sat_add_s(int a, int b) {
    s64 s = (s64)a + b;
    return s > 2147483647 ? 2147483647 : s < -2147483647 - 1 ? -2147483647 - 1 : (int)s;
}
unsigned select_bl(unsigned a, unsigned b, int c) { return a ^ ((a ^ b) & -(unsigned)(c != 0)); }
unsigned avg_floor(unsigned a, unsigned b) { return (a & b) + ((a ^ b) >> 1); }
unsigned avg_wide(unsigned a, unsigned b) { return (unsigned)(((u64)a + b) >> 1); }
unsigned next_pow2(unsigned v) {
    v--;
    v |= v >> 1;
    v |= v >> 2;
    v |= v >> 4;
    v |= v >> 8;
    v |= v >> 16;
    return v + 1;
}
int is_pow2(unsigned x) { return x && !(x & (x - 1)); }
unsigned low_bit(unsigned x) { return x & -x; }
unsigned clear_low(unsigned x) { return x & (x - 1); }
unsigned align_up(unsigned x) { return (x + 15) & ~15u; }
unsigned align_down(unsigned x, unsigned a) { return x & ~(a - 1); }
unsigned align_up_var(unsigned x, unsigned a) { return (x + a - 1) & -a; }
unsigned bf_extract(unsigned x) { return (x >> 5) & 0x7f; }
int bf_extract_s(unsigned x) { return (int)(x << 9) >> 25; }
unsigned bf_insert(unsigned x, unsigned v) { return (x & ~(0x3fu << 7)) | ((v & 0x3f) << 7); }
unsigned bf_clear(unsigned x) { return x & ~(0xffu << 12); }
unsigned merge_mask(unsigned a, unsigned b, unsigned m) { return (a & m) | (b & ~m); }
int bool_and(int a, int b) { return a && b; }
int bool_or_ne(int a, int b) { return (a != 0) | (b != 0); }
int in_range(unsigned x) { return x >= 10 && x < 20; }
int in_range_s(int x) { return x >= -5 && x <= 5; }
int is_digit(int c) { return c >= '0' && c <= '9'; }
int is_alpha(int c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
int sign_i(int x) { return (x > 0) - (x < 0); }
int cmp3(unsigned a, unsigned b) { return a < b ? -1 : a > b; }
unsigned tolower_bl(unsigned c) { return c | (((c - 'A') < 26u) << 5); }
unsigned gray(unsigned x) { return x ^ (x >> 1); }
unsigned mod_pow2(int x) { return (unsigned)x % 32; }
int smod_pow2(int x) { return x % 32; }
int sdiv_round(int x) { return (x + (x < 0 ? -8 : 8)) / 16; }
unsigned div_round_up(unsigned x) { return (x + 6) / 7; }
unsigned ms_to_ticks(unsigned ms) { return ms * 1000u / 1024u; }
unsigned crc_step(unsigned crc) { return (crc >> 1) ^ (0xEDB88320u & -(crc & 1)); }
unsigned lfsr(unsigned x) { return (x >> 1) ^ (-(x & 1u) & 0xD0000001u); }
unsigned hash_mix(unsigned h) {
    h ^= h >> 16;
    h *= 0x85ebca6bu;
    h ^= h >> 13;
    h *= 0xc2b2ae35u;
    h ^= h >> 16;
    return h;
}
