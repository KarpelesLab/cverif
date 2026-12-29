/* A static function whose declaration says the memory its first parameter points to is
   public.  pub_b.c has a static function of the same name that declares nothing. */
#include <stdint.h>
#include "cverif.h"

typedef struct {
    uint32_t p[4];
    uint32_t a;
} curve_t;

static inline uint32_t h_curve(const curve_t *PUBLIC cv, const uint32_t *x)
{
    return x[1] ^ cv->p[2];
}

uint32_t use_a(const curve_t *cv, const uint32_t *x)
{
    return h_curve(cv, x);
}
