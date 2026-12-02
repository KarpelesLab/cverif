/* Floating-point mutants: each MUTANT value changes the behaviour of exactly one function. */
#ifndef MUTANT
#define MUTANT 0
#endif

extern float ext_f(float);

const float mf_table_data[3] = {
    0.5f,
#if MUTANT == 10
    0.3f,
#else
    0.30000004f, /* one ulp above 0.3f */
#endif
    2.0f};

/* strict versus non-strict comparison */
int mf_lt(float a, float b) {
#if MUTANT == 1
    return a <= b;
#else
    return a < b;
#endif
}

/* a constant off by one unit in the last place */
float mf_ulp(float x) {
#if MUTANT == 2
    return x * 0.100000009f;
#else
    return x * 0.1f;
#endif
}

/* intermediate result kept in double precision */
float mf_prec(float a, float b, float c) {
#if MUTANT == 3
    return (float)((double)a * b + c);
#else
    return a * b + c;
#endif
}

float mf_sub(float a, float b) {
#if MUTANT == 4
    return b - a;
#else
    return a - b;
#endif
}

double mf_div(double a, double b) {
#if MUTANT == 5
    return b / a;
#else
    return a / b;
#endif
}

/* rounding step dropped */
int mf_round(float f) {
#if MUTANT == 6
    return (int)f;
#else
    return (int)(f + 0.5f);
#endif
}

/* reassociation */
float mf_assoc(float a, float b, float c) {
#if MUTANT == 7
    return a + (b + c);
#else
    return (a + b) + c;
#endif
}

/* differs only for NaN */
int mf_nan(float a, float b) {
#if MUTANT == 8
    return a >= b;
#else
    return !(a < b);
#endif
}

/* differs for negative values */
int mf_conv(double d) {
#if MUTANT == 9
    return (int)(unsigned)d;
#else
    return (int)d;
#endif
}

float mf_table(unsigned i) { return mf_table_data[i % 3]; }

/* differs only for -0.0 */
float mf_zero(float x) {
#if MUTANT == 11
    return x;
#else
    return x + 0.0f;
#endif
}

/* differs for NaN, infinities and negative values */
float mf_mul_zero(float x) {
#if MUTANT == 12
    return 0.0f;
#else
    return x * 0.0f;
#endif
}

/* 0.1 is a double constant here */
float mf_double_const(float x) {
#if MUTANT == 13
    return x * 0.1f;
#else
    return x * 0.1;
#endif
}

float mf_call(float x) {
#if MUTANT == 14
    return ext_f(x * 1.5f) + 1.0f;
#else
    return ext_f(x * 1.25f) + 1.0f;
#endif
}

/* division replaced by multiplication with an inexact reciprocal */
float mf_recip(float x) {
#if MUTANT == 15
    return x * (1.0f / 3.0f);
#else
    return x / 3.0f;
#endif
}

/* -(a - b) is not b - a when a == b */
float mf_negsub(float a, float b) {
#if MUTANT == 16
    return b - a;
#else
    return -(a - b);
#endif
}
