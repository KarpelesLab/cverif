/* `int` and `long` are distinct types for the aliasing rules although both have 32 bits, and
 * GCC's int32_t is `long` (clang's is `int`).  Both compilers keep a value stored through one
 * across a store to an object of the other; cverif treated all 4-byte integers as one type and
 * reported mismatches.  Found while triaging the random programs (their int32_t pointers). */
#include <stdint.h>

int g_int;
long g_long;

int32_t i32_vs_int(int32_t *p) {
    *p = 1;
    g_int = 2;
    return *p;
}

uint32_t u32_vs_int(uint32_t *p) {
    *p = 1;
    g_int = 2;
    return *p;
}

int int_vs_long(int *p) {
    *p = 1;
    g_long = 2;
    return *p;
}

long long_vs_int(long *p) {
    *p = 1;
    g_int = 2;
    return *p;
}
