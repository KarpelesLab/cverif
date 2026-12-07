/* Calls of abs, labs and llabs, which a freestanding compiler leaves to the library (#88).
   MUTANT: 0 as written; 1 the second abs is of the wrong element; 2 the second call is to
   another function. */
#include "cverif.h"
int abs(int);
long labs(long);
long long llabs(long long);
int other(int);
#ifndef MUTANT
#define MUTANT 0
#endif
int sum2(const signed char *s) {
#if MUTANT == 1
    return abs(s[0]) + abs(s[2]);
#elif MUTANT == 2
    return abs(s[0]) + other(s[1]);
#else
    return abs(s[0]) + abs(s[1]);
#endif
}
long lsum(long a, long b) { return labs(a) + b; }
long long lla(long long a) { return llabs(a) + 1; }
CT int ct_abs(SECRET int x, int y) { return abs(x) ^ y; }
