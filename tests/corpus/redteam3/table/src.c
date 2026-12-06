/* Calls through a constant table of 48 function pointers that the binary keeps among its
   code: the binary's indirect branch is the source's call through the same pointer, compared
   as one call whatever the entry (not one path per entry of the table). */
#include "common.h"

__attribute__((section(".text.tab"))) const handler_t tab[48] = {R8(1), R8(2), R8(3), R8(4), R8(5), R8(6)};
__attribute__((section(".text.tab2"))) const handler_t tab2[48] = {R8(1), R8(2), R8(3), R8(4), R8(5), R8(6)};

/* Controls. */
void dispatch(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x);
}
int dispatch_ret(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x);
    return p[0];
}

/* Mutants (bin.c): another entry, another argument, a table with two entries swapped (a
   difference of the table, reported as such). */
void d_index(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x);
}
void d_arg(int *p, unsigned k, int x) {
    if (k < 48)
        tab[k](p, x);
}
void d_swapped(int *p, unsigned k, int x) {
    if (k < 48)
        tab2[k](p, x);
}
