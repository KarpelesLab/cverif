/* The same reading, in a unit where only an inlined function shows it: refuted by what
   refute_a.c's code shows, the same compiler with the same options answering alike. */
#include "refute.h"
static inline int sq(int x) {
  _Static_assert(sizeof(int) == 4, "int");
  return x * x;
}
int b(int x) { return sq(x) + 1; }
