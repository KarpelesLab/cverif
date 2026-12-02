/* Signalling NaNs.  clang compiles a clamp at zero to VMAXNM, which returns a NaN for a
   signalling NaN where the source returns 0.  That is a difference unless signalling-NaN
   inputs are outside the contract (`--assume no-snan`).  MUTANT=1 differs for a quiet NaN as
   well: rejected either way. */
#ifndef MUTANT
#define MUTANT 0
#endif

float clamp0(float x) {
#if MUTANT == 1
    return !(x <= 0.0f) ? x : 0.0f;
#else
    return x > 0.0f ? x : 0.0f;
#endif
}
double dclamp0(double x) { return x > 0.0 ? x : 0.0; }
float clamp_hi(float x, float hi) { return x < hi ? x : hi; }

/* Nothing floating-point here: the assumption changes nothing. */
int iclamp0(int x) { return x > 0 ? x : 0; }
unsigned mix(unsigned a, unsigned b) { return (a ^ (b << 3)) + (a >> 2); }
