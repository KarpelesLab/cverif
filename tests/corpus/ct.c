/* Constant-time verification corpus (tests/ct.rs).
 *
 * ct_*    constant-time idioms: must be PROVED and constant time at every optimisation level,
 *         unless the test lists the build as one where the compiler introduces a leak.
 * leak_*  code that is not constant time: must be CT-VIOLATION.
 * cand_*  constant time in C, candidates for compiler-introduced leaks: the test lists the
 *         builds in which the machine code leaks.
 */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

void ext_consume(uint32_t v);
void ext_event(void);

/* ---- constant-time idioms ----------------------------------------------------------------- */

/* 0 when the 16 bytes are equal, -1 otherwise; every byte is read whatever the contents. */
CT int ct_memcmp16(const uint8_t *SECRET a, const uint8_t *SECRET b)
{
    uint32_t d = 0;
    for (int i = 0; i < 16; i++)
        d |= a[i] ^ b[i];
    return (int)((1 & ((d - 1) >> 8)) - 1);
}

/* The same over a public length. */
CT int ct_memcmp(const uint8_t *SECRET a, const uint8_t *SECRET b, size_t n)
{
    uint32_t d = 0;
    for (size_t i = 0; i < n; i++)
        d |= a[i] ^ b[i];
    return (int)((1 & ((d - 1) >> 8)) - 1);
}

/* c is 0 or 1.  The marks may be on any declaration. */
CT uint32_t ct_select(SECRET uint32_t c, uint32_t a, uint32_t b);

uint32_t ct_select(SECRET uint32_t c, SECRET uint32_t a, SECRET uint32_t b)
{
    uint32_t m = -c;
    return (a & m) | (b & ~m);
}

/* Swap x and y when swap is 1, leave them when it is 0. */
CT void ct_cswap8(SECRET uint32_t swap, uint32_t *SECRET x, uint32_t *SECRET y)
{
    uint32_t m = -swap;
    for (int i = 0; i < 8; i++) {
        uint32_t t = m & (x[i] ^ y[i]);
        x[i] ^= t;
        y[i] ^= t;
    }
}

static const uint8_t table16[16] = {
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
};

/* table16[idx & 15], reading every entry. */
CT uint32_t ct_lookup(SECRET uint32_t idx)
{
    uint32_t x = idx & 15, r = 0;
    for (uint32_t i = 0; i < 16; i++) {
        uint32_t eq = ((i ^ x) - 1) >> 31; /* 1 when i == x */
        r |= table16[i] & (0u - eq);
    }
    return r;
}

/* One step of a Montgomery ladder over a toy group: swap, add and double, swap back. */
CT void ct_ladder_step(SECRET uint32_t bit, uint32_t *SECRET r0, uint32_t *SECRET r1)
{
    uint32_t m = 0u - bit;
    uint32_t a = *r0, b = *r1;
    uint32_t t = m & (a ^ b);
    a ^= t;
    b ^= t;
    b = a * b + 7;
    a = a * a + 3;
    t = m & (a ^ b);
    a ^= t;
    b ^= t;
    *r0 = a;
    *r1 = b;
}

/* Unsigned minimum and maximum without comparisons (Hacker's Delight, 2-12). */
CT uint32_t ct_min(SECRET uint32_t a, SECRET uint32_t b)
{
    uint32_t d = a - b;
    uint32_t borrow = ((~a & b) | ((~a | b) & d)) >> 31; /* a < b */
    uint32_t m = 0u - borrow;
    return b ^ ((a ^ b) & m);
}

CT uint32_t ct_max(SECRET uint32_t a, SECRET uint32_t b)
{
    uint32_t d = a - b;
    uint32_t borrow = ((~a & b) | ((~a | b) & d)) >> 31;
    uint32_t m = 0u - borrow;
    return a ^ ((a ^ b) & m);
}

/* Shifts and rotations of a secret by a public amount. */
CT uint32_t ct_rotl(SECRET uint32_t x, uint32_t n)
{
    n &= 31;
    return (x << n) | (x >> ((32 - n) & 31));
}

CT uint32_t ct_shifts(SECRET uint32_t x, uint32_t n)
{
    return (x >> (n & 31)) ^ (x << ((n + 3) & 31)) ^ (uint32_t)((int32_t)x >> (n & 15));
}

/* ---- not constant time --------------------------------------------------------------------- */

/* Leaves at the first difference. */
CT int leak_memcmp(const uint8_t *SECRET a, const uint8_t *SECRET b, size_t n)
{
    for (size_t i = 0; i < n; i++)
        if (a[i] != b[i])
            return 1;
    return 0;
}

static const uint8_t sbox[256] = {
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
};

/* A secret-indexed table. */
CT uint32_t leak_sbox(SECRET uint32_t x)
{
    return sbox[x & 0xff];
}

/* Division by a public modulus: UDIV on the M3/M4, a library call on the M0. */
CT uint32_t leak_mod(SECRET uint32_t x, uint32_t m)
{
    return x % m;
}

/* A 64-bit product: UMULL, whose time depends on the operands on the Cortex-M3. */
CT uint64_t leak_mul64(SECRET uint32_t a, SECRET uint32_t b)
{
    return (uint64_t)a * b;
}

/* A branch on a secret. */
CT uint32_t leak_branch(SECRET uint32_t s, uint32_t x)
{
    if (s & 1)
        ext_event();
    return x + 1;
}

/* A load that only happens when the secret is set (a conditional load in an IT block). */
CT uint32_t leak_condload(SECRET uint32_t s, const uint32_t *p)
{
    uint32_t r = 0;
    if (s)
        r = *p;
    return r;
}

/* A secret handed to a function that is not known to be constant time. */
CT void leak_call(SECRET uint32_t s)
{
    ext_consume(s ^ 0x5a5a5a5a);
}

/* ---- constant time in C, candidates for compiler-introduced leaks ---------------------------- */

/* A select on a comparison mask. */
CT uint32_t cand_mask_lt(SECRET uint32_t a, SECRET uint32_t b, SECRET uint32_t x, SECRET uint32_t y)
{
    uint32_t m = 0u - (uint32_t)(a < b);
    return (x & m) | (y & ~m);
}

/* Normalisation of a secret to 0 or 1. */
CT uint32_t cand_nz(SECRET uint32_t a)
{
    return a != 0;
}

/* A select on a mask made from a normalisation. */
CT uint32_t cand_select_nz(SECRET uint32_t c, SECRET uint32_t a, SECRET uint32_t b)
{
    uint32_t m = 0u - (uint32_t)(c != 0);
    return (a & m) | (b & ~m);
}

/* An accumulated boolean: every byte is compared, the result is the conjunction. */
CT int cand_bool_acc(const uint8_t *SECRET a, const uint8_t *SECRET b)
{
    int ok = 1;
    for (int i = 0; i < 16; i++)
        ok &= a[i] == b[i];
    return ok;
}

/* The conditional operator on a secret: compiled to a select or to a branch. */
CT uint32_t cand_ternary(SECRET uint32_t c, SECRET uint32_t a, SECRET uint32_t b)
{
    return c ? a : b;
}

/* Absolute value with a sign mask. */
CT int32_t cand_abs(SECRET int32_t x)
{
    int32_t m = x >> 31;
    return (x ^ m) - m;
}

/* Minimum with a comparison mask. */
CT uint32_t cand_min_lt(SECRET uint32_t a, SECRET uint32_t b)
{
    return b ^ ((a ^ b) & (0u - (uint32_t)(a < b)));
}

/* Equality mask. */
CT uint32_t cand_eq_mask(SECRET uint32_t a, SECRET uint32_t b)
{
    return 0u - (uint32_t)(a == b);
}

/* Table scan with an equality mask from a comparison. */
CT uint32_t cand_lookup_eq(SECRET uint32_t idx)
{
    uint32_t x = idx & 15, r = 0;
    for (uint32_t i = 0; i < 16; i++)
        r |= table16[i] & (0u - (uint32_t)(i == x));
    return r;
}

/* Signed comparison to a mask, as in a constant-time signed maximum. */
CT int32_t cand_max_s(SECRET int32_t a, SECRET int32_t b)
{
    int32_t m = -(int32_t)(a > b);
    return (a & m) | (b & ~m);
}

/* Constant-time "is zero" in the style of crypto libraries. */
CT uint32_t cand_is_zero(SECRET uint32_t x)
{
    return 1 & ((x - 1) & ~x) >> 31;
}

/* A 64-bit comparison to a mask (secrets also on the stack). */
CT uint64_t cand_mask_lt64(SECRET uint64_t a, SECRET uint64_t b, SECRET uint64_t x, SECRET uint64_t y)
{
    uint64_t m = 0 - (uint64_t)(a < b);
    return (x & m) | (y & ~m);
}

/* Conditional negation by a secret bit. */
CT int32_t cand_cneg(SECRET int32_t x, SECRET uint32_t bit)
{
    int32_t m = -(int32_t)(bit & 1);
    return (x ^ m) - m;
}

/* ---- calls, secret objects, loops ------------------------------------------------------------ */

/* Not marked constant time: checked as constant time for what its callers give it. */
__attribute__((noinline)) uint32_t plain_helper(uint32_t x)
{
    return x * 3 + 1;
}

/* Not marked, and not constant time for a secret argument. */
__attribute__((noinline)) uint32_t plain_lookup_helper(uint32_t x)
{
    return sbox[(x >> 1) & 0x7f];
}

/* Secrets given to a constant-time function, for its secret parameters. */
CT uint32_t ct_calls_ct(SECRET uint32_t c, SECRET uint32_t a, uint32_t b)
{
    return ct_select(c & 1, a, b) ^ 1;
}

/* Secrets given to a function that is not marked: constant time for what it is given (and a
   violation under --no-ct-callees). */
CT uint32_t ct_calls_plain(SECRET uint32_t a)
{
    return plain_helper(a) + 1;
}

/* Secrets given to a function that is not marked and not constant time. */
CT uint32_t leak_calls_plain(SECRET uint32_t a)
{
    return plain_lookup_helper(a) + 1;
}

/* Secret contents of an object. */
SECRET uint8_t device_key[16];

CT uint32_t ct_key_diff(const uint8_t *in)
{
    uint32_t r = 0;
    for (int i = 0; i < 16; i++)
        r |= in[i] ^ device_key[i];
    return r;
}

CT uint32_t leak_key_index(void)
{
    return sbox[device_key[3]];
}

/* Functions that are not marked read the secret object: checked for their callers, which give
   them no secret argument, and their results are secret. */
__attribute__((noinline)) uint32_t key_byte_helper(uint32_t i)
{
    return device_key[i & 15];
}

CT uint32_t leak_key_result(void)
{
    return sbox[key_byte_helper(2)];
}

__attribute__((noinline)) uint32_t key_test_helper(void)
{
    uint32_t r = 0;
    for (int i = 0; i < 16 && device_key[i]; i++)
        r++;
    return r;
}

CT uint32_t leak_key_callee(void)
{
    return key_test_helper() + 1;
}

/* Marked on the command line only: --constant-time plain_lookup:k --secret session_nonce. */
uint32_t session_nonce;

uint32_t plain_lookup(uint32_t k, const uint32_t *tbl)
{
    return tbl[(k ^ session_nonce) & 7];
}

uint32_t plain_mix(uint32_t k, const uint32_t *tbl)
{
    return (k * 0x9e3779b9u) ^ tbl[3] ^ session_nonce;
}

/* A loop-carried index that becomes secret after the first iteration. */
CT uint32_t leak_carried(const uint8_t *SECRET k, size_t n)
{
    uint32_t idx = 0, r = 0;
    for (size_t i = 0; i < n; i++) {
        r ^= table16[idx];
        idx = k[i] & 15;
    }
    return r;
}


/* A delay line: the secret reaches the address of the table load in the third iteration,
   beyond what is explored before the proof by induction: the claim must not be that the loop
   runs in constant time. */
CT uint32_t leak_delay(const uint8_t *SECRET a, size_t n)
{
    uint32_t t0 = 0, t1 = 0, r = 0;
    for (size_t i = 0; i < n; i++) {
        r ^= table16[t1];
        t1 = t0;
        t0 = a[i] & 15;
    }
    return r;
}

/* ---- calls compared as calls (modular verification) ----------------------------------------- */

__attribute__((noinline)) CT uint32_t ct_mix_ni(SECRET uint32_t k, uint32_t x)
{
    return (k ^ x) * 0x9e3779b9u;
}

__attribute__((noinline)) CT uint32_t leak_sbox_ni(SECRET uint32_t x)
{
    return sbox[x & 0xff];
}

/* Secrets given to a constant-time function verified on its own: the claim rests on it. */
CT uint32_t ct_calls_ct_ni(SECRET uint32_t k, uint32_t x)
{
    return ct_mix_ni(k, x) + 1;
}

/* Secrets given to a function marked constant time that is not. */
CT uint32_t leak_calls_leaky(SECRET uint32_t k)
{
    return leak_sbox_ni(k) ^ 1;
}

/* ---- floating point ---------------------------------------------------------------------------- */

/* Constant time on the Cortex-M4 FPU (fixed cycle counts, VDIV 14); not shown to be elsewhere. */
CT float fp_scale(SECRET float x, float k)
{
    return x * k;
}

CT float fp_div(SECRET float x, float k)
{
    return x / k;
}

/* A branch on a floating-point comparison of a secret. */
CT uint32_t leak_fcmp(SECRET float a, float b)
{
    if (a < b)
        ext_event();
    return 7;
}
