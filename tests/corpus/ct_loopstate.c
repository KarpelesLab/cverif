/* Constant-time verification corpus (tests/ct.rs, `loop_state_*`): a loop step starts from
 * what was secret at the arrivals at the loop head, not from what was secret at the entry.  A
 * secret that reached a register, a stack slot or memory before the loop (made secret by a
 * call, or stored by the function itself) and is carried through the loop is secret in every
 * iteration.
 *
 *   ct_*    PROVED constant time.
 *   leak_*  not constant time: a division by the secret in the sixth iteration (CT-VIOLATION
 *           where an explored iteration reaches it, BOUNDED where only a step from an
 *           arbitrary iteration does).  Never PROVED.
 *   h_*     helpers, not marked; checked for their callers. */
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

uint32_t g_a[16];
uint32_t g_b[16];
uint32_t g_c[16];
uint32_t g_out;

NI void h_stash(uint32_t k) { g_a[3] = k; }
NI void h_stash2(uint32_t k) { g_c[3] = k; }
NI uint32_t h_mix(uint32_t k) { return k * 3u + 1u; }
NI void h_fill(uint32_t *p, uint32_t k) { p[1] = k; }
NI void h_use(uint32_t *p) { g_out += p[0]; }
NI void h_touch(void) { g_out += 1u; }

/* The secret in memory a call made secret before the loop. */
CT void leak_global(uint32_t SECRET k, uint32_t n)
{
    h_stash(k);
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (i == 5)
            acc += 1000u / (g_a[3] | 1u);
        acc += i;
    }
    g_out = acc;
}

/* The secret in a register: what a call given it returned before the loop. */
CT void leak_reg(uint32_t SECRET k, uint32_t n)
{
    uint32_t s = h_mix(k);
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (i == 5)
            acc += 1000u / (s | 1u);
        acc += i;
    }
    g_out = acc;
}

/* The secret in a stack slot a call wrote before the loop. */
CT void leak_stack(uint32_t SECRET k, uint32_t n)
{
    uint32_t buf[4] = {0, 0, 0, 0};
    h_fill(buf, k);
    h_use(buf);
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (i == 5)
            acc += 1000u / (buf[1] | 1u);
        acc += i;
    }
    g_out = acc;
}

/* The secret stored by the function itself before a call that leaves it where it is. */
CT void leak_stored(uint32_t SECRET k, uint32_t n)
{
    g_b[3] = k;
    h_touch();
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (i == 5)
            acc += 1000u / (g_b[3] | 1u);
        acc += i;
    }
    g_out = acc;
}

/* The secret introduced in one iteration and used in a later one. */
CT void leak_later(uint32_t SECRET k, uint32_t n)
{
    uint32_t acc = 0, s = 1;
    for (uint32_t i = 0; i < n; i++) {
        if (i == 5)
            acc += 1000u / (s | 1u);
        if (i == 2)
            s = k;
        acc += i;
    }
    g_out = acc;
}

/* The same secrets, only mixed in arithmetic that takes a fixed time. */
CT void ct_global(uint32_t SECRET k, uint32_t n)
{
    h_stash2(k);
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++)
        acc += g_c[3] ^ i;
    g_out = acc;
}

CT void ct_reg(uint32_t SECRET k, uint32_t n)
{
    uint32_t s = h_mix(k);
    uint32_t acc = 0;
    for (uint32_t i = 0; i < n; i++)
        acc += (s ^ i) + 1000u / ((i & 7u) | 1u);
    g_out = acc;
}
