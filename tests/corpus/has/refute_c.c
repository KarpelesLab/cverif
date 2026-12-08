/* The same reading, where the call is not the first thing the function does: no evidence
   (a compiler may know a branch is never taken, and take the call away with it). */
#include "refute.h"
int maybe(int x) {
  if (x > 3) {
    _Static_assert(sizeof(int) == 4, "int");
  }
  return x - 1;
}
