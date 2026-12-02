/* Hard-float calling convention, floating-point instructions and the <math.h> functions that
   are IEEE operations.  Compiled with -ffp-contract=off: a source `a * b + c` is two roundings. */

#include <math.h>

extern float ext_f2(float, float);
extern double ext_d2(double, double);
extern float ext_many(float, double, float, int, float, double, float, float, float, float, float);
extern double ext_spill(double, double, double, double, double, double, double, double, double, float);
extern void ext_log(const char *, ...);
extern int ext_int(int);
extern float ext_mix(int, float, long long, double);

struct v2 {
    float x, y;
};
struct v3 {
    float x, y, z;
};
struct d2 {
    double re, im;
};
struct mixed {
    float f;
    int i;
};

extern float ext_v2(struct v2);
extern float ext_v3(struct v3, struct v3);
extern double ext_d2s(struct d2);
extern float ext_mixed_s(struct mixed);

/* ---- arguments: back-filling, aggregates, the stack ---- */
float bf1(float a, double b, float c) { return a + c + (float)b; }
double bf2(float a, double b, float c, double d, float e) { return (a + c + e) * (b - d); }
float stack_floats(float a, float b, float c, float d, float e, float f, float g, float h, float i, float j,
                   float k, float l, float m, float n, float o, float p, float q, float r) {
    return a - r + q * i + p;
}
double stack_doubles(double a, double b, double c, double d, double e, double f, double g, double h, double i,
                     float j) {
    return a + i * j - h;
}
float ints_and_floats(int a, float b, int c, float d, long long e, int f, int g) {
    return a * b + c * d + (float)e + f - g;
}
float v2_sum(struct v2 v) { return v.x + v.y; }
float v3_dot(struct v3 a, struct v3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
double d2_abs2(struct d2 z) { return z.re * z.re + z.im * z.im; }
float mixed_s(struct mixed m) { return m.f + m.i; }
struct v2 v2_make(float x, float y) {
    struct v2 r = {x * 2, y + 1};
    return r;
}
struct v3 v3_scale(struct v3 v, float k) {
    struct v3 r = {v.x * k, v.y * k, v.z * k};
    return r;
}
struct d2 d2_conj(struct d2 z) {
    struct d2 r = {z.re, -z.im};
    return r;
}
struct mixed mixed_make(float f, int i) {
    struct mixed m = {f, i};
    return m;
}
float v2_after_stack(float a, float b, float c, float d, float e, float f, float g, float h, float i, float j,
                     float k, float l, float m, float n, struct v2 v) {
    return v.x - v.y + a + n;
}

/* ---- calls ---- */
float call_f2(float x) { return ext_f2(x, x * 3.0f) - 1.0f; }
double call_d2(double x, float y) { return ext_d2(y, x) * 2.0; }
float call_many(float a, double b) { return ext_many(a, b, a + 1, 7, a, b + 1, a, a, a, 2.5f, a); }
double call_spill(double x) { return ext_spill(x, 1, 2, 3, 4, 5, 6, 7, x * x, (float)x); }
void call_variadic(float x, double y) { ext_log("%f %f", x, y); }
float call_v2(float x) {
    struct v2 v = {x, -x};
    return ext_v2(v);
}
float call_v3(float a, float b) {
    struct v3 p = {a, b, 1.0f}, q = {b, a, 0.0f};
    return ext_v3(p, q);
}
double call_d2s(double re) {
    struct d2 z = {re, 0.5};
    return ext_d2s(z);
}
float call_mixed_s(float f) {
    struct mixed m = {f, 3};
    return ext_mixed_s(m);
}
float call_mix(int i, float f) { return ext_mix(i, f, 1LL << 40, f); }
/* Values live across calls stay in callee-saved registers s16-s31. */
float keep_across(float a, float b, float c) {
    float t = a * b;
    float u = ext_f2(c, a);
    float v = ext_f2(u, t);
    return t + u + v + c;
}
float int_then_float(float x) { return ext_int((int)x) + x; }

/* ---- comparisons and selections ---- */
float sel_gt(float a, float b, float x, float y) { return a > b ? x : y; }
float sel_eq(float a, float b, float x, float y) { return a == b ? x : y; }
float sel_ge(float a, float b) { return a >= b ? a - b : b - a; }
double dsel_lt(double a, double b) { return a < b ? b : a; }
int unordered(float a, float b) { return a != a || b != b; }
int cmp_chain(float a, float b) {
    if (a < b)
        return -1;
    if (a > b)
        return 1;
    if (a == b)
        return 0;
    return 2;
}
int dcmp_chain(double a, double b) { return (a <= b) + 2 * (a >= b) + 4 * (a != b); }

/* ---- <math.h> functions that are IEEE operations ---- */
float m_sqrtf(float x) { return sqrtf(x); }
double m_sqrt(double x) { return sqrt(x); }
float m_fmaf(float a, float b, float c) { return fmaf(a, b, c); }
double m_fma(double a, double b, double c) { return fma(a, b, c); }
float m_fminf(float a, float b) { return fminf(a, b); }
float m_fmaxf(float a, float b) { return fmaxf(a, b); }
double m_fmax(double a, double b) { return fmax(a, b); }
float m_truncf(float x) { return truncf(x); }
float m_floorf(float x) { return floorf(x); }
float m_ceilf(float x) { return ceilf(x); }
float m_roundf(float x) { return roundf(x); }
float m_rintf(float x) { return rintf(x); }
float m_nearbyintf(float x) { return nearbyintf(x); }
double m_floor(double x) { return floor(x); }
double m_round(double x) { return round(x); }
float m_hypot_ish(float x, float y) { return sqrtf(x * x + y * y); }
float m_fabsf(float x) { return fabsf(x); }

/* The same through the compiler's built-ins, which it expands into instructions where the
   floating-point unit has them (VSQRT; VFMA; VRINT*, VMAXNM, VMINNM on FPv5) even when
   compiling freestanding. */
float b_sqrtf(float x) { return __builtin_sqrtf(x); }
double b_sqrt(double x) { return __builtin_sqrt(x); }
float b_fmaf(float a, float b, float c) { return __builtin_fmaf(a, b, c); }
double b_fma(double a, double b, double c) { return __builtin_fma(a, b, c); }
float b_fms(float a, float b, float c) { return __builtin_fmaf(-a, b, c); }
float b_fnma(float a, float b, float c) { return __builtin_fmaf(-a, b, -c); }
float b_fnms(float a, float b, float c) { return __builtin_fmaf(a, b, -c); }
float b_fminf(float a, float b) { return __builtin_fminf(a, b); }
float b_fmaxf(float a, float b) { return __builtin_fmaxf(a, b); }
double b_fmin(double a, double b) { return __builtin_fmin(a, b); }
float b_truncf(float x) { return __builtin_truncf(x); }
float b_floorf(float x) { return __builtin_floorf(x); }
float b_ceilf(float x) { return __builtin_ceilf(x); }
float b_roundf(float x) { return __builtin_roundf(x); }
float b_rintf(float x) { return __builtin_rintf(x); }
float b_nearbyintf(float x) { return __builtin_nearbyintf(x); }
double b_trunc(double x) { return __builtin_trunc(x); }
double b_ceil(double x) { return __builtin_ceil(x); }
int b_round_to_int(float x) { return (int)__builtin_roundf(x); }
int b_floor_to_int(double x) { return (int)__builtin_floor(x); }
unsigned b_ceil_to_uint(float x) { return (unsigned)__builtin_ceilf(x); }
float b_dist(float x, float y) { return __builtin_sqrtf(x * x + y * y); }

/* ---- conversions ---- */
int to_fixed16(float x) { return (int)(x * 65536.0f); }
float from_fixed16(int x) { return x / 65536.0f; }
unsigned to_u(float x) { return (unsigned)x; }
float from_u(unsigned u) { return (float)u; }
double from_i_d(int i) { return i; }
int from_d_i(double d) { return (int)d; }
float narrow(double d) { return (float)d; }
double widen(float f) { return f; }
short f_to_short(float f) { return (short)f; }
long long f_to_ll(float f) { return (long long)f; }
float ll_to_f(long long v) { return (float)v; }

/* ---- arithmetic shapes ---- */
float mla(float acc, float a, float b) { return acc + a * b; }
float mls(float acc, float a, float b) { return acc - a * b; }
float nmla(float acc, float a, float b) { return -acc - a * b; }
float nmls(float acc, float a, float b) { return a * b - acc; }
float nmul(float a, float b) { return -(a * b); }
double dmla(double acc, double a, double b) { return acc + a * b; }
float consts(float x) { return x * 0.25f + 31.0f - x / 3.0f; }
double dconsts(double x) { return x * 1.5 - 0.125; }

/* ---- loops and memory ---- */
/* (Loops whose trip count depends on the input are explored to a bound, see loops.c.) */
float sum_6(const float *p) {
    float s = 0;
    for (int i = 0; i < 6; i++)
        s += p[i];
    return s;
}
double dot_4(const double *a, const double *b) {
    double s = 0;
    for (int i = 0; i < 4; i++)
        s += a[i] * b[i];
    return s;
}
void scale_5(float *p, float k) {
    for (int i = 0; i < 5; i++)
        p[i] *= k;
}
float poly4(float x) {
    static const float c[4] = {1.0f, -0.5f, 0.25f, -0.125f};
    float r = 0;
    for (int i = 3; i >= 0; i--)
        r = r * x + c[i];
    return r;
}
void store_pair(double *out, float a, float b) {
    out[0] = a;
    out[1] = (double)a * b;
}
float many_locals(float a, float b, float c, float d) {
    float t[8];
    for (int i = 0; i < 8; i++)
        t[i] = a * i + b;
    return t[1] + t[7] * c - d;
}
/* Input-dependent trip counts: proved by induction, floating-point registers included. */
float sum_bytes_n(const unsigned char *p, unsigned n) {
    float s = 0;
    for (unsigned i = 0; i < n; i++)
        s += p[i];
    return s;
}
float power_n(unsigned n, float r) {
    float s = 1.0f;
    for (unsigned i = 0; i < n; i++)
        s *= r;
    return s;
}
double decay_n(unsigned n, double x) {
    double s = 0;
    for (unsigned i = 0; i < n; i++)
        s = s * 0.5 + x;
    return s;
}
struct dwrap {
    double d;
};
struct dwrap dwrap_make(double d) {
    struct dwrap w = {d * 2};
    return w;
}
double dwrap_get(struct dwrap w) { return w.d + 1; }
