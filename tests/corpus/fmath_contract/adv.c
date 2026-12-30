/* Callers whose binary (built with -DBINARY) is not their source: what a call of fabs,
 * fmax or fmin may and may not be taken for.  The routines are right ones. */
float fabsf(float);
float fmaxf(float, float);
float fminf(float, float);
typedef unsigned int u32;
static inline u32 bitsf(float x) { union { float f; u32 u; } v; v.f = x; return v.u; }

#ifdef BINARY
/* Two calls need not choose the same way: not 1 for every argument. */
int twice(float a, float b) { return bitsf(fmaxf(a, b)) == bitsf(fmaxf(b, a)); }
int again(float a, float b) { return bitsf(fmaxf(a, b)) == bitsf(fmaxf(a, b)); }
/* The arguments exchanged: the same set of values, so the one call is the other. */
float swapped(float a, float b) { return fmaxf(b, a); }
/* Another function, another constant, another argument: differences. */
float wrongop(float a, float b) { return fminf(a, b); }
float wrongconst(float x) { return fmaxf(0.0f, fminf(x, 2.0f)); }
float third(float a, float b, float c) { return fmaxf(a, c); }
/* The sign of fabs of a NaN is the routine's to choose: not 0 for every argument. */
u32 signobs(float x) { return bitsf(fabsf(x)) >> 31; }
/* The bits of what the routine returns, whatever it chooses: the same call. */
u32 bitsmax(float a, float b) { return bitsf(fmaxf(a, b)); }
u32 bitsabs(float x) { return bitsf(fabsf(x)); }
/* A comparison is no call of fmax: it differs for a NaN. */
float notmax(float a, float b) { return fmaxf(a, b); }
#else
int twice(float a, float b) { return 1; }
int again(float a, float b) { return 1; }
float swapped(float a, float b) { return fmaxf(a, b); }
float wrongop(float a, float b) { return fmaxf(a, b); }
float wrongconst(float x) { return fmaxf(0.0f, fminf(x, 1.0f)); }
float third(float a, float b, float c) { return fmaxf(a, b); }
u32 signobs(float x) { return 0; }
u32 bitsmax(float a, float b) { return bitsf(fmaxf(a, b)); }
u32 bitsabs(float x) { return bitsf(fabsf(x)); }
float notmax(float a, float b) { return a > b ? a : b; }
#endif
