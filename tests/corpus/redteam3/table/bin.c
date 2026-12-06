#include "common.h"

__attribute__((section(".text.tab"))) const handler_t tab[48] = {R8(1), R8(2), R8(3), R8(4), R8(5), R8(6)};
/* h13 and h14 swapped */
__attribute__((section(".text.tab2"))) const handler_t tab2[48] = {h10, h11, h12, h14, h13, h15, h16, h17, R8(2), R8(3), R8(4), R8(5), R8(6)};

void dispatch(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x);
}
int dispatch_ret(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x);
    return p[0];
}
void d_index(int *p, unsigned k, int x) {
    if (k < 47)
        tab[k + 1](p, x);
    else if (k == 47)
        tab[0](p, x);
}
void d_arg(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x + (k == 3));
}
void d_swapped(int *p, unsigned k, int x) {
    if (k < 48)
        tab2[k](p, x);
}
