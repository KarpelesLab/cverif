/* Constant-time verification corpus (tests/ct.rs, `memory_routines_*`): the memory routines of
 * the C library given secrets, and what memory holds after them.
 *
 *   ct_*    PROVED constant time.
 *   leak_*  CT-VIOLATION. */
#include <stddef.h>
#include <stdint.h>
#include "cverif.h"

/* The C library's (newlib declares the wiping functions in string.h and strings.h). */
extern void *memcpy(void *d, const void *s, size_t n);
extern void *memset(void *d, int c, size_t n);
extern void explicit_bzero(void *p, size_t n);
extern void bzero(void *p, size_t n);

static const uint8_t tbl[16] = {7, 3, 9, 12, 0, 5, 14, 1, 8, 2, 15, 6, 11, 4, 10, 13};

/* Public globals: a buffer, a number of rounds. */
uint8_t g_buf[16];
uint32_t g_rounds = 4;

/* ---- wiping: explicit_bzero -> bzero -> memset (Trezor's memzero) ------------------------- */

CT void ct_memzero(void *SECRET p, size_t n)
{
    explicit_bzero(p, n);
}

CT void ct_bzero(void *SECRET p, size_t n)
{
    bzero(p, n);
}

/* Zeros stored into secret memory leave public memory public. */
CT uint32_t ct_wipe_then_global(uint8_t *SECRET k)
{
    explicit_bzero(k, 16);
    return tbl[g_rounds & 15];
}

/* A secret length: how long the wipe takes depends on it. */
CT void leak_wipe_secret_len(uint8_t *SECRET k)
{
    explicit_bzero(g_buf, k[0] & 15);
}

/* ---- copies ----------------------------------------------------------------------------- */

/* Secret bytes copied into secret memory: public memory stays public. */
CT uint32_t ct_copy_into_secret(uint8_t *SECRET d, const uint8_t *SECRET s, size_t n)
{
    memcpy(d, s, n & 15);
    return tbl[g_rounds & 15];
}

/* What memcpy returns is its destination, a public pointer. */
CT uint32_t ct_copy_result(uint8_t *SECRET d, const uint8_t *SECRET s)
{
    uint8_t *r = memcpy(d, s, 16);
    return tbl[(uintptr_t)r & 15];
}

/* Secret values stored in a local array, copied by memcpy into a public buffer, used as an
 * index. */
CT int leak_copy_local(const uint8_t *SECRET k, unsigned n)
{
    uint8_t t[16];
    for (int i = 0; i < 16; i++)
        t[i] = k[i] ^ 1;
    memcpy(g_buf, t, n & 15);
    return tbl[g_buf[0] & 15];
}

/* Secret bytes copied into a public buffer, used as an index. */
CT int leak_copy_direct(const uint8_t *SECRET k, unsigned n)
{
    memcpy(g_buf, k, n & 15);
    return tbl[g_buf[0] & 15];
}

/* A secret fill byte. */
CT int leak_fill_secret(const uint8_t *SECRET k, unsigned n)
{
    memset(g_buf, k[0], n & 15);
    return tbl[g_buf[1] & 15];
}

/* A secret fill byte into secret memory, the secret then read back: secret. */
CT int leak_fill_into_secret(uint8_t *SECRET d, const uint8_t *SECRET k)
{
    memset(d, k[0], 16);
    return tbl[d[3] & 15];
}

/* ---- copies into a local object or a parameter's memory ------------------------------------- */

/* Secret bytes copied into a local array: public memory stays public. */
CT uint32_t ct_copy_local_then_global(const uint8_t *SECRET k, unsigned n)
{
    uint8_t t[16] = {0};
    memcpy(t, k, n & 15);
    return tbl[g_rounds & 15] + t[3];
}

/* ... and the array is secret. */
CT int leak_copy_local_index(const uint8_t *SECRET k, unsigned n)
{
    uint8_t t[16] = {0};
    memcpy(t, k, n & 15);
    return tbl[t[3] & 15];
}

/* After secret bytes are copied behind out, another pointer may alias it. */
CT int leak_copy_param_alias(const uint8_t *SECRET k, uint8_t *out, const uint8_t *pub, unsigned n)
{
    memcpy(out, k, n & 15);
    return tbl[pub[0] & 15];
}
