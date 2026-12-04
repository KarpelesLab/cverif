/* SHA-2 shapes of trezor-crypto's sha2.c (Trezor One builds it at -O3): the SHA-256
 * compression function with its rounds in loops, and double-word arithmetic of SHA-512.
 * MUTANT=n builds a wrong version for the tests. */
typedef unsigned int u32;
typedef unsigned long long u64;

#define ROTR32(b, x) (((x) >> (b)) | ((x) << (32 - (b))))
#define ROTR64(b, x) (((x) >> (b)) | ((x) << (64 - (b))))
#define Ch(x, y, z) (((x) & (y)) ^ ((~(x)) & (z)))
#define Maj(x, y, z) (((x) & (y)) ^ ((x) & (z)) ^ ((y) & (z)))
#if MUTANT == 1
#define Sigma1_256(x) (ROTR32(6, (x)) ^ ROTR32(12, (x)) ^ ROTR32(25, (x)))
#else
#define Sigma1_256(x) (ROTR32(6, (x)) ^ ROTR32(11, (x)) ^ ROTR32(25, (x)))
#endif
#define Sigma0_256(x) (ROTR32(2, (x)) ^ ROTR32(13, (x)) ^ ROTR32(22, (x)))
#define sigma0_256(x) (ROTR32(7, (x)) ^ ROTR32(18, (x)) ^ ((x) >> 3))
#define sigma1_256(x) (ROTR32(17, (x)) ^ ROTR32(19, (x)) ^ ((x) >> 10))
#define Sigma0_512(x) (ROTR64(28, (x)) ^ ROTR64(34, (x)) ^ ROTR64(39, (x)))
#if MUTANT == 3
#define Sigma1_512(x) (ROTR64(14, (x)) ^ ROTR64(18, (x)) ^ ROTR64(40, (x)))
#else
#define Sigma1_512(x) (ROTR64(14, (x)) ^ ROTR64(18, (x)) ^ ROTR64(41, (x)))
#endif

static const u32 K256[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};

/* As trezor-crypto 1.14.3 has it (SHA2_UNROLL_TRANSFORM undefined). */
void sha256_Transform(const u32 *state_in, const u32 *data, u32 *state_out) {
    u32 a = 0, b = 0, c = 0, d = 0, e = 0, f = 0, g = 0, h = 0, s0 = 0, s1 = 0;
    u32 T1 = 0, T2 = 0, W256[16] = {0};
    int j = 0;
    a = state_in[0]; b = state_in[1]; c = state_in[2]; d = state_in[3];
    e = state_in[4]; f = state_in[5]; g = state_in[6]; h = state_in[7];
    j = 0;
    do {
        T1 = h + Sigma1_256(e) + Ch(e, f, g) + K256[j] + (W256[j] = *data++);
        T2 = Sigma0_256(a) + Maj(a, b, c);
        h = g; g = f; f = e; e = d + T1; d = c; c = b; b = a; a = T1 + T2;
        j++;
    } while (j < 16);
    do {
        s0 = W256[(j + 1) & 0x0f];
        s0 = sigma0_256(s0);
        s1 = W256[(j + 14) & 0x0f];
        s1 = sigma1_256(s1);
#if MUTANT == 2
        if (j == 50)
            s1 ^= 1;
#endif
        T1 = h + Sigma1_256(e) + Ch(e, f, g) + K256[j] + (W256[j & 0x0f] += s1 + W256[(j + 9) & 0x0f] + s0);
        T2 = Sigma0_256(a) + Maj(a, b, c);
        h = g; g = f; f = e; e = d + T1; d = c; c = b; b = a; a = T1 + T2;
        j++;
    } while (j < 64);
    state_out[0] = state_in[0] + a; state_out[1] = state_in[1] + b;
    state_out[2] = state_in[2] + c; state_out[3] = state_in[3] + d;
    state_out[4] = state_in[4] + e; state_out[5] = state_in[5] + f;
    state_out[6] = state_in[6] + g; state_out[7] = state_in[7] + h;
    a = b = c = d = e = f = g = h = T1 = T2 = 0;
}

/* The first temporary of a SHA-512 round: four 64-bit additions, done in halves. */
u64 sha512_t1(u64 h, u64 e, u64 f, u64 g, u64 k) {
#if MUTANT == 4
    return h + Sigma1_512(e) + Ch(e, f, g) + k + 1;
#else
    return h + Sigma1_512(e) + Ch(e, f, g) + k;
#endif
}

/* One SHA-512 round on a state in memory. */
void sha512_round(const u64 *in, const u64 *data, u64 *out, u64 k) {
    u64 a = in[0], b = in[1], c = in[2], d = in[3], e = in[4], f = in[5], g = in[6], h = in[7];
    u64 T1 = h + Sigma1_512(e) + Ch(e, f, g) + k + data[0];
    u64 T2 = Sigma0_512(a) + Maj(a, b, c);
    out[0] = T1 + T2;
    out[4] = d + T1;
}
