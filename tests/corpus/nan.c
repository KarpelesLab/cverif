/* Which NaN an operation returns is left open: the compiler applies identities such as
   x * 1 = x on one path where the source cannot (its operand is not a constant there), and
   the two sides then hold different NaNs for a NaN input.  None of this is a difference. */

/* The reproducer: on the path where the count is 1, the binary returns k itself. */
__attribute__((noinline)) static unsigned count_pos(const float *p, unsigned n) {
    unsigned c = 0;
    for (unsigned i = 0; i < n; i++)
        c += p[i] > 0.0f;
    return c;
}
float scaled_count(const float *p, unsigned n, float k) { return (float)count_pos(p, n) * k; }

/* x * 1 = x where the compiler knows the factor */
float mul_known_one(float x, unsigned n) {
    if (n == 1)
        return x * (float)n;
    return x + 2.0f;
}
double dmul_known_one(double x, unsigned n) {
    if (n == 1)
        return (double)n * x;
    return x;
}

/* x + (-0) = x */
float add_known_negzero(float x, unsigned n) {
    if (n == 0)
        return x + -(float)n;
    return x;
}

/* a + b against b + a with two NaN operands (nan_of keeps the first one) */
float add_known(float a, float b, unsigned n) {
    if (n == 1)
        return a + b * (float)n;
    return a - b;
}
double dadd_known(double a, double b, unsigned n) {
    if (n == 1)
        return b * (double)n + a;
    return a;
}

/* (-a) * b = -(a * b) with a NaN b */
float negmul_known(float a, float b, unsigned n) {
    if (n == 1)
        return -a * (b * (float)n);
    return a * b;
}

/* stores and arguments of floating-point type */
extern void sink_f(float);
extern void sink_d(double);
void store_known(float *out, float x, unsigned n) {
    if (n == 1)
        *out = x * (float)n;
}
void pass_known(float x, double y, unsigned n) {
    if (n == 1) {
        sink_f(x * (float)n);
        sink_d(y * (double)n);
    }
}
volatile float vf;
void vstore_known(float x, unsigned n) {
    if (n == 1)
        vf = (float)n * x;
}
