/* Cipher and hash building blocks: long straight-line code made of rotates, xors and adds. */
#include "rw_common.h"

#define ROTL32(x, n) (((x) << (n)) | ((x) >> (32 - (n))))
#define ROTR32(x, n) (((x) >> (n)) | ((x) << (32 - (n))))

/* XTEA: two Feistel rounds (one cycle). */
void xtea_cycle(uint32_t v[2], const uint32_t key[4], uint32_t sum) {
    uint32_t v0 = v[0], v1 = v[1];
    v0 += (((v1 << 4) ^ (v1 >> 5)) + v1) ^ (sum + key[sum & 3]);
    sum += 0x9e3779b9u;
    v1 += (((v0 << 4) ^ (v0 >> 5)) + v0) ^ (sum + key[(sum >> 11) & 3]);
    v[0] = v0;
    v[1] = v1;
}

/* XTEA encryption with 4 cycles (reduced round count keeps the proof quick). */
void xtea_encrypt4(uint32_t v[2], const uint32_t key[4]) {
    uint32_t v0 = v[0], v1 = v[1], sum = 0;
    for (unsigned i = 0; i < 4; i++) {
        v0 += (((v1 << 4) ^ (v1 >> 5)) + v1) ^ (sum + key[sum & 3]);
        sum += 0x9e3779b9u;
        v1 += (((v0 << 4) ^ (v0 >> 5)) + v0) ^ (sum + key[(sum >> 11) & 3]);
    }
    v[0] = v0;
    v[1] = v1;
}

#define QR(a, b, c, d)                                                                             \
    do {                                                                                           \
        a += b;                                                                                    \
        d ^= a;                                                                                    \
        d = ROTL32(d, 16);                                                                         \
        c += d;                                                                                    \
        b ^= c;                                                                                    \
        b = ROTL32(b, 12);                                                                         \
        a += b;                                                                                    \
        d ^= a;                                                                                    \
        d = ROTL32(d, 8);                                                                          \
        c += d;                                                                                    \
        b ^= c;                                                                                    \
        b = ROTL32(b, 7);                                                                          \
    } while (0)

void chacha_quarter(uint32_t x[4]) {
    uint32_t a = x[0], b = x[1], c = x[2], d = x[3];
    QR(a, b, c, d);
    x[0] = a;
    x[1] = b;
    x[2] = c;
    x[3] = d;
}

/* One column round over the full 16-word state. */
void chacha_column_round(uint32_t s[16]) {
    QR(s[0], s[4], s[8], s[12]);
    QR(s[1], s[5], s[9], s[13]);
    QR(s[2], s[6], s[10], s[14]);
    QR(s[3], s[7], s[11], s[15]);
}

/* SHA-256 pieces. */
#define CH(x, y, z) (((x) & (y)) ^ (~(x) & (z)))
#define MAJ(x, y, z) (((x) & (y)) ^ ((x) & (z)) ^ ((y) & (z)))
#define BSIG0(x) (ROTR32(x, 2) ^ ROTR32(x, 13) ^ ROTR32(x, 22))
#define BSIG1(x) (ROTR32(x, 6) ^ ROTR32(x, 11) ^ ROTR32(x, 25))
#define SSIG0(x) (ROTR32(x, 7) ^ ROTR32(x, 18) ^ ((x) >> 3))
#define SSIG1(x) (ROTR32(x, 17) ^ ROTR32(x, 19) ^ ((x) >> 10))

uint32_t sha256_ch(uint32_t x, uint32_t y, uint32_t z) { return CH(x, y, z); }
uint32_t sha256_maj(uint32_t x, uint32_t y, uint32_t z) { return MAJ(x, y, z); }
uint32_t sha256_schedule(const uint32_t w[16], unsigned t) {
    return SSIG1(w[(t + 14) & 15]) + w[(t + 9) & 15] + SSIG0(w[(t + 1) & 15]) + w[t & 15];
}

/* One compression round on the working variables a..h (state[0..7]). */
void sha256_round(uint32_t s[8], uint32_t k, uint32_t w) {
    uint32_t t1 = s[7] + BSIG1(s[4]) + CH(s[4], s[5], s[6]) + k + w;
    uint32_t t2 = BSIG0(s[0]) + MAJ(s[0], s[1], s[2]);
    s[7] = s[6];
    s[6] = s[5];
    s[5] = s[4];
    s[4] = s[3] + t1;
    s[3] = s[2];
    s[2] = s[1];
    s[1] = s[0];
    s[0] = t1 + t2;
}

static const uint32_t sha256_k4[4] = {0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5};

void sha256_rounds4(uint32_t s[8], const uint32_t w[4]) {
    for (unsigned i = 0; i < 4; i++)
        sha256_round(s, sha256_k4[i], w[i]);
}

/* xorshift32 and an LCG. */
uint32_t xorshift32(uint32_t x) {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return x;
}
uint32_t lcg_next(uint32_t *state) {
    *state = *state * 1664525u + 1013904223u;
    return *state >> 16;
}

/* MurmurHash3 finaliser and FNV-1a over four bytes. */
uint32_t fmix32(uint32_t h) {
    h ^= h >> 16;
    h *= 0x85ebca6bu;
    h ^= h >> 13;
    h *= 0xc2b2ae35u;
    h ^= h >> 16;
    return h;
}
uint32_t fnv1a_4(const uint8_t p[4]) {
    uint32_t h = 2166136261u;
    for (unsigned i = 0; i < 4; i++) {
        h ^= p[i];
        h *= 16777619u;
    }
    return h;
}

/* GF(2^8) helpers from AES. */
uint8_t xtime(uint8_t x) { return (uint8_t)((x << 1) ^ ((x >> 7) * 0x1b)); }
uint32_t mix_column(uint32_t col) {
    uint8_t a0 = (uint8_t)col, a1 = (uint8_t)(col >> 8), a2 = (uint8_t)(col >> 16), a3 = (uint8_t)(col >> 24);
    uint8_t t = a0 ^ a1 ^ a2 ^ a3;
    uint8_t b0 = a0 ^ t ^ xtime(a0 ^ a1);
    uint8_t b1 = a1 ^ t ^ xtime(a1 ^ a2);
    uint8_t b2 = a2 ^ t ^ xtime(a2 ^ a3);
    uint8_t b3 = a3 ^ t ^ xtime(a3 ^ a0);
    return (uint32_t)b0 | (uint32_t)b1 << 8 | (uint32_t)b2 << 16 | (uint32_t)b3 << 24;
}

/* Constant-time select and compare. */
uint32_t ct_select(uint32_t mask_bit, uint32_t a, uint32_t b) {
    uint32_t m = 0u - (mask_bit & 1);
    return (a & m) | (b & ~m);
}
bool ct_equal4(const uint8_t a[4], const uint8_t b[4]) {
    uint8_t d = 0;
    for (unsigned i = 0; i < 4; i++)
        d |= a[i] ^ b[i];
    return ((uint32_t)d - 1) >> 31;
}
