/* See pub_a.c: this unit's static function of that name declares nothing public, and
   branches on what its first parameter points to, after a call that may have left the
   secrets anywhere. */
#include <stdint.h>
#include "cverif.h"

#if defined(__clang__) || defined(__CVERIF__)
#define NI __attribute__((noinline))
#else
#define NI __attribute__((noipa))
#endif

typedef struct {
    uint32_t p[4];
    uint32_t a;
} curve_t;

uint32_t g_sink;
uint32_t *g_dest = &g_sink;

NI void h_unknown(const uint8_t *k)
{
    *g_dest = k[0];
}

static NI uint32_t h_curve(const curve_t *cv, const uint32_t *x)
{
    if (cv->a)
        return x[0] + cv->p[1];
    return x[1] ^ cv->p[2];
}

CT uint32_t top_b(const uint32_t *SECRET x, const curve_t *cv)
{
    h_unknown((const uint8_t *)x);
    return h_curve(cv, x);
}
