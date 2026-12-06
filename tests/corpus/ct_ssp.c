/* Constant-time verification corpus (tests/ct.rs, `stack_protector_*`), built with
 * -fstack-protector-all: the canary check of the epilogue branches to __stack_chk_fail, which
 * takes no arguments and does not return, while registers still hold secret pointers. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

NI void h_xor(uint8_t *d, const uint8_t *s, size_t n)
{
    for (size_t i = 0; i < n; i++)
        d[i] ^= s[i];
}

/* A local buffer and a helper given secrets, the secret pointers kept in registers up to the
 * canary check. */
CT void ct_ssp(uint8_t *SECRET st, const uint8_t *SECRET msg)
{
    uint8_t buf[16];
    for (size_t i = 0; i < 16; i++)
        buf[i] = st[i];
    h_xor(buf, msg, 16);
    h_xor(st, buf, 16);
}

/* The same with a secret-indexed store: still a violation. */
CT void leak_ssp(uint8_t *SECRET st, const uint8_t *SECRET msg)
{
    uint8_t buf[16];
    for (size_t i = 0; i < 16; i++)
        buf[i] = st[i];
    buf[msg[0] & 15] = 1;
    h_xor(st, buf, 16);
}
