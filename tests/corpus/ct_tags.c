/* Constant-time marks shipped in a symbol table (tests/ct.rs, `symbol_table_marks`): nothing
 * here is annotated; the table marks the functions with `ct=...` and the key with `secret`. */
#include <stddef.h>
#include <stdint.h>

/* Marked `secret` by the table. */
uint8_t round_keys[16];

static const uint8_t sbox[16] = {12, 5, 6, 11, 9, 0, 10, 13, 3, 14, 15, 8, 4, 7, 1, 2};

/* ct=*a,*b: constant time. */
uint32_t tag_compare(const uint8_t *a, const uint8_t *b, size_t n)
{
    uint32_t d = 0;
    for (size_t i = 0; i < n; i++)
        d |= a[i] ^ b[i];
    return (1 & ((d - 1) >> 8)) - 1;
}

/* ct=*a,*b: returns at the first difference. */
uint32_t tag_compare_leaky(const uint8_t *a, const uint8_t *b, size_t n)
{
    for (size_t i = 0; i < n; i++)
        if (a[i] != b[i])
            return 1;
    return 0;
}

/* ct: mixes the secret key into a public value. */
uint32_t tag_key_mix(uint32_t x)
{
    uint32_t r = x;
    for (int i = 0; i < 16; i++)
        r = (r * 31u) ^ round_keys[i];
    return r;
}

/* ct: indexes a table with a key byte. */
uint32_t tag_key_lookup(uint32_t x)
{
    return sbox[round_keys[x & 15]];
}
