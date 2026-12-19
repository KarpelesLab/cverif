/* Floating-point contraction (C11 6.5p8): within one expression the compiler may evaluate
 * `a * b + c` as a fused multiply-add, rounded once (GCC's default -ffp-contract=fast in the
 * GNU modes, clang's -ffp-contract=on).  Each function below may be compiled either way. */

float madd(float a, float b, float c) { return a * b + c; }
float msub(float a, float b, float c) { return a * b - c; }
float nmsub(float a, float b, float c) { return c - a * b; }
float two(float a, float b, float c, float d) { return a * b + c * d; }
float chain(float a, float b, float c, float d, float e) { return a * b + c * d + e; }
float horner(float x, const float *k) { return ((k[0] * x + k[1]) * x + k[2]) * x + k[3]; }
float scale(float x) { return x * 2.0f + 0.5f; }
void axpy(float *y, float a, float x) { *y += a * x; }

float dot(const float *a, const float *b, int n)
{
    float s = 0.0f;
    for (int i = 0; i < n; i++)
        s += a[i] * b[i];
    return s;
}

double dmadd(double a, double b, double c) { return a * b + c; }

/* Not one expression: the product is stored, then added.  GCC's -ffp-contract=fast fuses
 * across the statement, -ffp-contract=on (clang's default) does not (see
 * fpcontract_fast.c). */
float across(float a, float b, float c)
{
    float t = a * b;
    return t + c;
}

/* A cast removes extra range and precision: the product is rounded, but with
 * -ffp-contract=fast, where it is fused all the same. */
float cast(float a, float b, float c) { return (float)(a * b) + c; }
