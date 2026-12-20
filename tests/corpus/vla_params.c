/* Array parameter bounds that determine the stride of a row (#216). */
#include <stdint.h>

/* A prototype has no bounds to evaluate. */
void rows(uint8_t, uint8_t, const uint8_t [*][*], uint8_t [*]);
void rows(const uint8_t n, const uint8_t m, const uint8_t a[m][n], uint8_t out[n]) {
    for (uint8_t j = 0; j < n; j++)
        out[j] = a[0][j] ^ a[1][j];
}

int second(int n, const int a[][n]) {
#ifdef MUTANT
    return a[0][1];
#else
    return a[1][0];
#endif
}

/* The original value of n determines both the offset and sizeof. */
unsigned saved(unsigned n, const uint8_t (*a)[n]) {
    n += 3;
#ifdef MUTANT
    return (*a)[0] + n + sizeof *a;
#else
    return a[1][0] + n + sizeof *a;
#endif
}

unsigned previous(unsigned n, const uint8_t (*a)[n]) {
    --a;
    return a[0][0];
}

unsigned offset(unsigned n, unsigned i, const uint16_t a[][n + 1]) {
    return (*(i + a))[2];
}

int distinct(int n, int m, const int a[][n], const int b[][m]) {
    return a[1][0] ^ b[1][0];
}

unsigned cube(unsigned n, unsigned m, const uint8_t a[][m][n]) {
    return a[1][1][1];
}

unsigned evaluated(unsigned n, const uint16_t a[][n]) {
    unsigned i = 0;
    unsigned bytes = sizeof a[++i];
    return i + bytes;
}

int distance(int n, const int (*a)[n], const int (*b)[n]) {
    return a - b;
}

enum { width = 5 };
int shadow(int width, const int a[][width]) {
    return a[1][0];
}
