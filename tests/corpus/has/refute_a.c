/* The reading where _Static_assert is a call: a(), whose code the image has, would call
   static_assert first thing, and the image has no such symbol: no build of it was linked. */
#include "refute.h"
int a(int x) {
  _Static_assert(sizeof(int) == 4, "int");
  return x + 1;
}
