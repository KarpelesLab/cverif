/* From a random program (seed 3043): no pointer can point to a bit-field, so GCC assumes a store
 * to a bit-field through `p->bf` does not change a scalar read through another pointer unless
 * the structure has an addressable member of that type.  cverif recorded no access for
 * bit-fields, so no type rule applied to them, and reported mismatches. */
#include <stdint.h>

struct s0 {
    unsigned int f0 : 5;
    signed char f1;
    unsigned int f2 : 14;
};

struct s1 {
    unsigned int a;
    unsigned int b;
};

unsigned long store_bf(unsigned long *a0, struct s0 *a1) {
    unsigned long before = *a0;
    a1->f2 = 0x30;
    return before - *a0;
}

unsigned long store_member(unsigned long *a0, struct s1 *a1) {
    unsigned long before = *a0;
    a1->b = 0x30;
    return before - *a0;
}

unsigned store_bf_uint(unsigned *a0, struct s0 *a1) {
    unsigned before = *a0;
    a1->f2 = 0x30;
    return before - *a0;
}
