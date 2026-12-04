/* Constant-time verification corpus (tests/ct_paper.rs): the examples of Schneider et al.,
 * "Breaking Bad: How Compilers Break Constant-Time Implementations" (ASIA CCS 2025), as small
 * C functions with their secrets marked (see docs/review-breaking-bad.md).  Each bb_* function
 * is constant time in C; the test lists the builds in which the compilers make machine code
 * that is not.  The helpers are those of the libraries the paper cites (BearSSL inner.h,
 * HACL* FStar_UInt, BoringSSL constant_time_*, Botan donna128), marked constant time so that a
 * build that does not inline them (-O0, -Os) is checked as a caller of constant-time callees.
 * With BB_UNMARKED_HELPERS defined (for cverif only: a compiler sees no marks either way) they
 * are not marked, and cverif checks them as constant time for what their callers give them.
 * dc_* functions declassify (DECLASSIFY of cverif.h). */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

#ifdef BB_UNMARKED_HELPERS
#define HCT
#else
#define HCT CT
#endif

/* ---- Listing 1b: select with a mask (cryptocoding) ----------------------------------- */
static inline HCT uint32_t create_bitmask(SECRET uint32_t bit)
{
    return 0u - ((bit | (0u - bit)) >> 31);
}

CT uint32_t bb_ct_sel(uint32_t x, uint32_t y, SECRET uint32_t bit)
{
    uint32_t mask = create_bitmask(bit);
    return (x & mask) | (y & ~mask);
}

/* The same with secret operands too. */
CT uint32_t bb_ct_sel_s(SECRET uint32_t x, SECRET uint32_t y, SECRET uint32_t bit)
{
    uint32_t mask = create_bitmask(bit);
    return (x & mask) | (y & ~mask);
}

/* ---- Listing 2: HACL* cmovznz4 (P-256) ------------------------------------------------- */
static inline HCT uint32_t eq_mask(SECRET uint32_t a, SECRET uint32_t b)   /* FStar_UInt32_eq_mask */
{
    uint32_t x = a ^ b;
    uint32_t minus_x = ~x + 1u;
    uint32_t x_or_minus_x = x | minus_x;
    uint32_t xnx = x_or_minus_x >> 31;
    return xnx - 1u;
}

CT void bb_cmovznz4(SECRET uint32_t cin, const uint32_t *SECRET x, const uint32_t *SECRET y,
                    uint32_t *SECRET r)
{
    uint32_t mask = ~eq_mask(cin, 0u);
    for (int i = 0; i < 4; i++)
        r[i] = (y[i] & mask) | (x[i] & ~mask);
}

/* Listing 2a as printed: one limb. */
CT void bb_cmovznz1(SECRET uint32_t cin, const uint32_t *SECRET x, const uint32_t *SECRET y,
                    uint32_t *SECRET r)
{
    uint32_t mask = ~eq_mask(cin, 0u);
    r[0] = (y[0] & mask) | (x[0] & ~mask);
}

/* 64-bit limbs, as HACL* P-256 has them (uint64_t on a 32-bit core). */
static inline HCT uint64_t eq_mask64(SECRET uint64_t a, SECRET uint64_t b)
{
    uint64_t x = a ^ b;
    uint64_t minus_x = ~x + 1u;
    uint64_t x_or_minus_x = x | minus_x;
    uint64_t xnx = x_or_minus_x >> 63;
    return xnx - 1u;
}

CT void bb_cmovznz4_64(SECRET uint64_t cin, const uint64_t *SECRET x, const uint64_t *SECRET y,
                       uint64_t *SECRET r)
{
    uint64_t mask = ~eq_mask64(cin, 0u);
    for (int i = 0; i < 4; i++)
        r[i] = (y[i] & mask) | (x[i] & ~mask);
}

/* ---- Listing 3: Botan GHASH key schedule ----------------------------------------------- */
CT uint64_t bb_ghash_precompute(SECRET uint64_t H0, SECRET uint64_t H1)
{
    const uint64_t R = 0xE100000000000000ull;
    const uint64_t carry = R * (H1 & 1);
    return (H0 >> 1) ^ carry;
}

/* ---- Listing 4: Botan donna128 operator+= --------------------------------------------- */
typedef struct { uint64_t h, l; } donna128;

CT void bb_donna128_add(donna128 *SECRET a, const donna128 *SECRET x)
{
    a->l += x->l;
    a->h += x->h;
    const uint64_t carry = (a->l < x->l);
    a->h += carry;
}

/* By value (the operator inlined into a caller). */
CT uint64_t bb_donna128_add_hi(SECRET uint64_t al, SECRET uint64_t ah, SECRET uint64_t xl,
                               SECRET uint64_t xh)
{
    uint64_t l = al + xl;
    uint64_t h = ah + xh;
    uint64_t carry = (l < xl);
    return h + carry;
}

/* ---- Listing 5: BearSSL check_scalar (ec_p256_m31.c) ---------------------------------- */
static inline HCT uint32_t NOT(SECRET uint32_t ctl) { return ctl ^ 1; }
static inline HCT uint32_t GT(SECRET uint32_t x, SECRET uint32_t y)
{
    uint32_t z = y - x;
    return (z ^ ((x ^ y) & (x ^ z))) >> 31;
}
static inline HCT int32_t CMP(SECRET uint32_t x, SECRET uint32_t y)
{
    return (int32_t)GT(x, y) | -(int32_t)GT(y, x);
}
static inline HCT uint32_t EQ0(SECRET int32_t x)
{
    uint32_t q = (uint32_t)x;
    return ~(q | -q) >> 31;
}
static inline HCT uint32_t NEQ(SECRET uint32_t x, SECRET uint32_t y)
{
    uint32_t q = x ^ y;
    return (q | -q) >> 31;
}
static inline HCT uint32_t LT0(SECRET int32_t x) { return (uint32_t)x >> 31; }
static inline HCT uint32_t EQ(SECRET uint32_t x, SECRET uint32_t y)
{
    uint32_t q = x ^ y;
    return NOT((q | -q) >> 31);
}
static inline HCT uint32_t MUX(SECRET uint32_t ctl, SECRET uint32_t x, SECRET uint32_t y)
{
    return y ^ (-ctl & (x ^ y));
}

static const unsigned char P256_N[] = {
    0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xBC, 0xE6, 0xFA, 0xAD, 0xA7, 0x17, 0x9E, 0x84, 0xF3, 0xB9, 0xCA, 0xC2, 0xFC, 0x63, 0x25, 0x51};

CT uint32_t bb_check_scalar(const unsigned char *SECRET k)
{
    uint32_t z = 0;
    int32_t c = 0;
    for (size_t u = 0; u < 32; u++)
        z |= k[u];
    for (size_t u = 0; u < 32; u++)
        c |= -(int32_t)EQ0(c) & CMP(k[u], P256_N[u]);
    return NEQ(z, 0) & LT0(c);
}

/* ---- Listing 6: BearSSL modpow_opt conditional copy ------------------------------------ */
CT void bb_ccopy_mask(SECRET uint32_t condition, uint32_t *SECRET x, const uint32_t *SECRET y,
                      const uint32_t *SECRET z, size_t len)
{
    uint32_t mask1 = -EQ(condition, 0);
    uint32_t mask2 = ~mask1;
    for (size_t i = 0; i < len; i++)
        x[i] = (mask1 & y[i]) | (mask2 & z[i]);
}

/* i62 flavour: 64-bit words. */
CT void bb_ccopy_mask64(SECRET uint32_t condition, uint64_t *SECRET x, const uint64_t *SECRET y,
                        const uint64_t *SECRET z, size_t len)
{
    uint64_t mask1 = -(uint64_t)EQ(condition, 0);
    uint64_t mask2 = ~mask1;
    for (size_t i = 0; i < len; i++)
        x[i] = (mask1 & y[i]) | (mask2 & z[i]);
}

/* Four words (the conditional copy of a small integer). */
CT void bb_ccopy_mask4(SECRET uint32_t condition, uint32_t *SECRET x, const uint32_t *SECRET y,
                       const uint32_t *SECRET z)
{
    uint32_t mask1 = -EQ(condition, 0);
    uint32_t mask2 = ~mask1;
    for (size_t i = 0; i < 4; i++)
        x[i] = (mask1 & y[i]) | (mask2 & z[i]);
}

/* BearSSL's own MUX. */
CT uint32_t bb_mux(SECRET uint32_t ctl, SECRET uint32_t x, SECRET uint32_t y)
{
    return MUX(ctl & 1, x, y);
}

/* ---- Section 7: an expensive operation that a secret lets skip -------------------------- */
CT uint32_t bb_skip_div(uint32_t a, uint32_t b, SECRET uint32_t skip)
{
    uint32_t m = 0u - (skip & 1);
    uint32_t q = a / (b | 1);
    return (a & m) | (q & ~m);
}

/* GHASH-style conditional xor of a constant by a secret bit (32-bit). */
CT uint32_t bb_cond_xor(SECRET uint32_t h)
{
    return (h >> 1) ^ (0xE1000000u * (h & 1));
}

/* ---- BoringSSL bn_mul_comba / bn_sqr_comba carry chain --------------------------------- */
#define mul_add_c(a, b, c0, c1, c2)              \
    do {                                         \
        uint64_t t = (uint64_t)(a) * (b);        \
        uint32_t lo = (uint32_t)t, hi = (uint32_t)(t >> 32); \
        c0 += lo;                                \
        hi += (c0 < lo);                         \
        c1 += hi;                                \
        c2 += (c1 < hi);                         \
    } while (0)

CT void bb_mul_comba2(uint32_t *SECRET r, const uint32_t *SECRET a, const uint32_t *SECRET b)
{
    uint32_t c1 = 0, c2 = 0, c3 = 0;
    mul_add_c(a[0], b[0], c1, c2, c3);
    r[0] = c1; c1 = 0;
    mul_add_c(a[0], b[1], c2, c3, c1);
    mul_add_c(a[1], b[0], c2, c3, c1);
    r[1] = c2; c2 = 0;
    mul_add_c(a[1], b[1], c3, c1, c2);
    r[2] = c3;
    r[3] = c1;
}

/* ---- Listing 7: BoringSSL fiat_p256_point_add, the "nontrivial double" test ------------- */
static inline HCT uint32_t constant_time_msb_w(SECRET uint32_t a) { return 0u - (a >> 31); }
static inline HCT uint32_t constant_time_is_zero_w(SECRET uint32_t a)
{
    return constant_time_msb_w(~a & (a - 1));
}

void point_double(void);

/* The mask itself, which BoringSSL computes in constant time before declassifying it. */
CT uint32_t bb_is_nontriv_double(SECRET uint32_t xneq, SECRET uint32_t yneq, SECRET uint32_t z1nz,
                                 SECRET uint32_t z2nz)
{
    return constant_time_is_zero_w(xneq | yneq) & ~constant_time_is_zero_w(z1nz) &
           ~constant_time_is_zero_w(z2nz);
}

/* ---- Botan hex_decode: character classification with masks ----------------------------- */
static inline HCT uint32_t ct_is_lt(SECRET uint32_t a, SECRET uint32_t b)
{
    return 0u - ((a ^ ((a ^ b) | ((a - b) ^ b))) >> 31);
}
static inline HCT uint32_t ct_in_range(SECRET uint32_t x, SECRET uint32_t lo, SECRET uint32_t hi)
{
    return ~ct_is_lt(x, lo) & ct_is_lt(x, hi + 1);
}

CT uint32_t bb_hex_char(SECRET uint32_t input)
{
    uint32_t c = input & 0xff;
    uint32_t is_alpha_upper = ct_in_range(c, 'A', 'F');
    uint32_t is_alpha_lower = ct_in_range(c, 'a', 'f');
    uint32_t is_decimal = ct_in_range(c, '0', '9');
    uint32_t ret = 0xff;
    ret = (is_decimal & (c - '0')) | (~is_decimal & ret);
    ret = (is_alpha_upper & (c - 'A' + 10)) | (~is_alpha_upper & ret);
    ret = (is_alpha_lower & (c - 'a' + 10)) | (~is_alpha_lower & ret);
    return ret;
}

/* ---- Declassification: BoringSSL's point addition branches on a declassified mask ---------- */
#define NONTRIVIAL_DOUBLE(xneq, yneq, z1nz, z2nz)                                          \
    (constant_time_is_zero_w((xneq) | (yneq)) & ~constant_time_is_zero_w(z1nz) &          \
     ~constant_time_is_zero_w(z2nz))

/* The source branches on the declassified mask: allowed, the mask is revealed. */
CT uint32_t dc_point_add(SECRET uint32_t xneq, SECRET uint32_t yneq, SECRET uint32_t z1nz,
                         SECRET uint32_t z2nz)
{
    if (DECLASSIFY(NONTRIVIAL_DOUBLE(xneq, yneq, z1nz, z2nz))) {
        point_double();
        return 1;
    }
    return 0;
}

/* The same source, for a second implementation in tests/corpus/ct_paper.s. */
CT uint32_t dc_point_add2(SECRET uint32_t xneq, SECRET uint32_t yneq, SECRET uint32_t z1nz,
                          SECRET uint32_t z2nz)
{
    if (DECLASSIFY(NONTRIVIAL_DOUBLE(xneq, yneq, z1nz, z2nz))) {
        point_double();
        return 1;
    }
    return 0;
}

/* Without the declassification the branch is on a secret: never constant time. */
CT uint32_t dc_point_add_nd(SECRET uint32_t xneq, SECRET uint32_t yneq, SECRET uint32_t z1nz,
                            SECRET uint32_t z2nz)
{
    if (NONTRIVIAL_DOUBLE(xneq, yneq, z1nz, z2nz)) {
        point_double();
        return 1;
    }
    return 0;
}

/* A declassified verdict of a constant-time comparison (a MAC check). */
CT int dc_verify(const uint8_t *SECRET a, const uint8_t *SECRET b)
{
    uint32_t d = 0;
    for (int i = 0; i < 16; i++)
        d |= a[i] ^ b[i];
    return DECLASSIFY(d) == 0 ? 0 : -1;
}

/* Only whether the bytes are all equal is released, not where they differ: a loop that
 * stops at the first difference reveals more, and is a violation however declassified. */
CT int dc_verify_early(const uint8_t *SECRET a, const uint8_t *SECRET b)
{
    uint32_t d = 0;
    for (int i = 0; i < 16; i++)
        d |= a[i] ^ b[i];
    return DECLASSIFY(d != 0) ? -1 : 0;
}
