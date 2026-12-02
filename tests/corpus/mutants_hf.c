/* Hard-float mutants: each MUTANT value changes the behaviour of exactly one function.  Built
   with -ffp-contract=off, so that `a * b + c` in the source is two roundings. */
#ifndef MUTANT
#define MUTANT 0
#endif

extern float ext_ff(float, float);
extern double ext_df(double, float);

/* fused instead of separately rounded */
float mh_fused(float a, float b, float c) {
#if MUTANT == 1
    return __builtin_fmaf(a, b, c);
#else
    return a * b + c;
#endif
}

/* separately rounded instead of fused */
float mh_unfused(float a, float b, float c) {
#if MUTANT == 2
    return a * b + c;
#else
    return __builtin_fmaf(a, b, c);
#endif
}

/* fused with the addend negated instead of the product */
float mh_fms(float a, float b, float c) {
#if MUTANT == 3
    return __builtin_fmaf(a, b, -c);
#else
    return __builtin_fmaf(-a, b, c);
#endif
}

/* conversion to an integer rounding to nearest instead of toward zero */
int mh_conv(float x) {
#if MUTANT == 4
    return (int)__builtin_rintf(x);
#else
    return (int)x;
#endif
}

/* ties away from zero instead of to even */
float mh_round(float x) {
#if MUTANT == 5
    return __builtin_roundf(x);
#else
    return __builtin_rintf(x);
#endif
}

/* floor instead of truncation */
float mh_floor(float x) {
#if MUTANT == 6
    return __builtin_floorf(x);
#else
    return __builtin_truncf(x);
#endif
}

/* swapped operands */
float mh_swap_div(float a, float b) {
#if MUTANT == 7
    return b / a;
#else
    return a / b;
#endif
}

float mh_swap_fma(float a, float b, float c) {
#if MUTANT == 8
    return __builtin_fmaf(a, c, b);
#else
    return __builtin_fmaf(a, b, c);
#endif
}

/* swapped arguments of an external call (both in floating-point registers) */
float mh_swap_call(float a, float b) {
#if MUTANT == 9
    return ext_ff(b, a);
#else
    return ext_ff(a, b);
#endif
}

/* single instead of double precision */
double mh_single(double a, double b) {
#if MUTANT == 10
    return (float)a * (float)b;
#else
    return a * b;
#endif
}

/* double instead of single precision for an intermediate result */
float mh_double(float a, float b, float c) {
#if MUTANT == 11
    return (float)((double)a * b - c);
#else
    return a * b - c;
#endif
}

/* an argument converted to single precision on its way to a double parameter */
double mh_call_prec(double x, float y) {
#if MUTANT == 12
    return ext_df((float)x, y);
#else
    return ext_df(x, y);
#endif
}

/* maxNum instead of a comparison (differs for NaN and signed zeros) */
float mh_max(float a, float b) {
#if MUTANT == 13
    return __builtin_fmaxf(a, b);
#else
    return a > b ? a : b;
#endif
}

/* >= instead of > in a selection */
float mh_select(float a, float b, float x, float y) {
#if MUTANT == 14
    return a >= b ? x : y;
#else
    return a > b ? x : y;
#endif
}

/* square root of the absolute value */
float mh_sqrt(float x) {
#if MUTANT == 15
    return __builtin_sqrtf(__builtin_fabsf(x));
#else
    return __builtin_sqrtf(x);
#endif
}

/* the value of a callee-saved register is lost across a call */
float mh_keep(float a, float b) {
    float t = a * b;
#if MUTANT == 16
    float u = ext_ff(t, b);
    return u + a;
#else
    float u = ext_ff(t, b);
    return u + t;
#endif
}

/* minNum instead of maxNum */
double mh_minmax(double a, double b) {
#if MUTANT == 17
    return __builtin_fmin(a, b);
#else
    return __builtin_fmax(a, b);
#endif
}

/* fixed-point scaling off by one bit */
int mh_fixed(float x) {
#if MUTANT == 18
    return (int)(x * 32768.0f);
#else
    return (int)(x * 65536.0f);
#endif
}

/* a loop accumulating in double precision */
float mh_loop(unsigned n, float r) {
#if MUTANT == 19
    double s = 1.0;
#else
    float s = 1.0f;
#endif
    for (unsigned i = 0; i < n; i++)
        s *= r;
    return s;
}

/* a number where the source gives a NaN (x - x is NaN for infinities and NaNs) */
float mh_nan_lost(float x) {
#if MUTANT == 20
    return 0.0f;
#else
    return x - x;
#endif
}

/* a NaN where the source gives a number */
float mh_nan_made(float x) {
#if MUTANT == 21
    return x < 1.0f ? x * 2.0f : __builtin_nanf("");
#else
    return x < 1.0f ? x * 2.0f : 1.0f;
#endif
}
