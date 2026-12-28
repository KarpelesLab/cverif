/* A function whose proof is the solver's work, not the building of terms (issue #256):
   the product of three sums of 64-bit values is a few dozen terms, and showing that the
   machine code computes it is a search that goes on until a limit of the run ends it.  A
   function was asked to give its memory up only where it built a term, so one in such a
   search answered nothing for as long as the search lasted.  The small functions before
   and after it are verified by the same thread when the run has one. */
#include <stdint.h>

uint32_t before(uint32_t a, uint32_t b) {
    return (a ^ b) + (a & 3u);
}

uint64_t product(uint64_t a, uint64_t b, uint64_t c) {
    return (a + b) * (b + c) * (c + a);
}

uint32_t after(uint32_t a, uint32_t b) {
    return (a | b) - (a & b);
}
