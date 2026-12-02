/* Floating point: arithmetic, comparisons, conversions, constants. */

extern float ext_f(float);
extern double ext_d(double);
extern float ext_mixed(int, float, double, float, long long, float);
extern void ext_sink(float, double);

struct vec2 {
    float x, y;
};
struct sample {
    unsigned char tag;
    float gain;
    double bias;
};

const float f_table[4] = {0.5f, 1.0f, 1.5f, -2.25f};
const double d_table[3] = {0.1, 1e100, -0x1.8p-3};
float f_state = 3.25f;
double d_state = 1.0 / 3;
const struct sample f_sample = {7, 1.25f, -0.5};

/* ---- arithmetic ---- */
float f_add(float a, float b) { return a + b; }
float f_sub(float a, float b) { return a - b; }
float f_mul(float a, float b) { return a * b; }
float f_div(float a, float b) { return a / b; }
float f_neg(float a) { return -a; }
float f_expr(float a, float b, float c) { return (a + b) * c - a / b; }
double d_add(double a, double b) { return a + b; }
double d_sub(double a, double b) { return a - b; }
double d_mul(double a, double b) { return a * b; }
double d_div(double a, double b) { return a / b; }
double d_neg(double a) { return -a; }
double d_expr(double a, double b, double c) { return (a - b) / c + a * b; }

/* ---- constants ---- */
float f_scale(float x) { return x * 2.0f + 0.5f; }
float f_half(float x) { return x / 2.0f; }
float f_tenth(float x) { return x / 10.0f; }
float f_minus(float x) { return x - 1.5f; }
float f_times_neg(float x) { return x * -3.0f; }
float f_double_const(float x) { return x * 0.5; }
float f_double_const2(float x) { return x * 0.1; }
float f_const(void) { return 1.0f / 3.0f; }
double d_const(void) { return 0.1 + 0.2; }
double d_scale(double x) { return x * 1.5 - 0.25; }
int f_fold(void) { return (int)(2.5f * 4) + (1.5 < 2.5) + (int)-7.9; }

/* ---- comparisons ---- */
int f_lt(float a, float b) { return a < b; }
int f_le(float a, float b) { return a <= b; }
int f_gt(float a, float b) { return a > b; }
int f_ge(float a, float b) { return a >= b; }
int f_eq(float a, float b) { return a == b; }
int f_ne(float a, float b) { return a != b; }
int f_not_lt(float a, float b) { return !(a < b); }
int f_isnan(float a) { return a != a; }
int f_is_zero(float a) { return a == 0.0f; }
int f_is_neg(float a) { return a < 0.0f; }
int f_truth(float a) { return a ? 3 : 4; }
int f_not(float a) { return !a; }
int f_and(float a, float b) { return a && b; }
int f_range(float x) { return x >= 0.0f && x <= 1.0f; }
int f_lt_double_const(float x) { return x < 0.5; }
int d_lt(double a, double b) { return a < b; }
int d_ge(double a, double b) { return a >= b; }
int d_eq(double a, double b) { return a == b; }
int d_ne(double a, double b) { return a != b; }
int d_truth(double a) { return a ? 1 : 2; }
float f_max(float a, float b) { return a > b ? a : b; }
float f_abs(float x) { return x < 0 ? -x : x; }
float f_clamp(float x, float lo, float hi) {
    if (x < lo)
        return lo;
    if (x > hi)
        return hi;
    return x;
}
double d_min(double a, double b) { return a < b ? a : b; }
int f_sign(float x) {
    if (x > 0)
        return 1;
    if (x < 0)
        return -1;
    return 0;
}

/* ---- conversions ---- */
float i_to_f(int i) { return i; }
float u_to_f(unsigned u) { return u; }
float ll_to_f(long long v) { return v; }
float ull_to_f(unsigned long long v) { return v; }
double i_to_d(int i) { return i; }
double u_to_d(unsigned u) { return u; }
double ll_to_d(long long v) { return v; }
float c_to_f(unsigned char c) { return c; }
float s_to_f(short s) { return s; }
int f_to_i(float f) { return (int)f; }
unsigned f_to_u(float f) { return (unsigned)f; }
long long f_to_ll(float f) { return (long long)f; }
int d_to_i(double d) { return (int)d; }
unsigned d_to_u(double d) { return (unsigned)d; }
long long d_to_ll(double d) { return (long long)d; }
unsigned long long d_to_ull(double d) { return (unsigned long long)d; }
short f_to_s(float f) { return (short)f; }
unsigned char f_to_uc(float f) { return (unsigned char)f; }
double f_to_d(float f) { return f; }
float d_to_f(double d) { return (float)d; }
int f_percent(float f) { return (int)(f * 100); }
float f_avg(int a, int b) { return (a + b) / 2.0f; }
float i_ratio(int a, int b) { return (float)a / (float)b; }
double mixed_sum(float f, int i, double d) { return f + i + d; }
float f_round_trip(float f) { return (float)(double)f; }

/* ---- memory ---- */
float f_table_get(unsigned i) { return f_table[i & 3]; }
float f_table_sum(void) { return f_table[0] + f_table[1] + f_table[2] + f_table[3]; }
double d_table_get(unsigned i) { return d_table[i % 3]; }
float f_state_get(void) { return f_state; }
void f_state_scale(float k) { f_state *= k; }
void d_state_add(double v) { d_state += v; }
float f_sample_gain(void) { return f_sample.gain * (float)f_sample.bias; }
float vec_dot(const struct vec2 *a, const struct vec2 *b) { return a->x * b->x + a->y * b->y; }
void vec_scale(struct vec2 *v, float k) {
    v->x *= k;
    v->y *= k;
}
float vec_len2(struct vec2 v) { return v.x * v.x + v.y * v.y; }
float arr_sum4(const float *p) {
    float s = 0;
    for (int i = 0; i < 4; i++)
        s += p[i];
    return s;
}
void arr_fill(float *p, float v) {
    for (int i = 0; i < 3; i++)
        p[i] = v;
}
float f_incr(float *p) { return (*p)++; }
float f_local(float a) {
    float t[2] = {a, 1.0f};
    t[1] += t[0];
    return t[1];
}

/* ---- typical signal code ---- */
float lerp(float a, float b, float t) { return a + (b - a) * t; }
float fir3(const float *x) { return 0.25f * x[0] + 0.5f * x[1] + 0.25f * x[2]; }
float iir_step(float *state, float in) {
    float out = 0.9f * *state + 0.1f * in;
    *state = out;
    return out;
}
int adc_to_millivolts(unsigned raw) { return (int)(raw * 3300.0f / 4095.0f); }
float celsius(int raw) { return (raw - 500) * 0.1f; }
double poly(double x) { return (2.0 * x + 3.0) * x - 1.0; }

/* ---- calls ---- */
float call_f(float x) { return ext_f(x * 2.0f) + 1.0f; }
double call_d(double x) { return ext_d(x) - x; }
float call_mixed(float a, double d) { return ext_mixed(1, a, d, 2.5f, 7, a + 1.0f); }
void call_sink(int i) { ext_sink(i, i * 0.5); }
static float helper_sq(float x) { return x * x; }
float call_internal(float a, float b) { return helper_sq(a) + helper_sq(b); }

/* ---- more shapes ---- */
struct vec2 vec_add(struct vec2 a, struct vec2 b) {
    struct vec2 r = {a.x + b.x, a.y + b.y};
    return r;
}
float f_fabs(float x) { return __builtin_fabsf(x); }
double d_fabs(double x) { return __builtin_fabs(x); }
float f_dist(float a, float b) { return __builtin_fabsf(a - b); }
int f_ordered(float a) { return a == a; }
int f_between(float x, float lo, float hi) { return x < lo || x > hi; }
int f_eq_one(float x) { return x == 1.0f; }
int d_nonzero(double x) { return x != 0.0; }
float f_times2(float x) { return x * 2; }
double d_quarter(double x) { return x / 4; }
float f_eighth(float x) { return x / 8.0f; }
float f_neg_twice(float x) { return -x * 2.0f; }
float f_cross(float a, float b, float c, float d) { return a * b - c * d; }
float f_plus_int(float x, int i) {
    x += i;
    return x;
}
float f_preinc(float x) { return ++x; }
double d_postdec(double *p) { return (*p)--; }
float u8_to_f(unsigned char c) { return c / 255.0f; }
float bool_to_f(_Bool b) { return b; }
_Bool f_to_bool(float f) { return f; }
unsigned short f_to_us(float f) { return (unsigned short)f; }
signed char d_to_sc(double d) { return (signed char)d; }
double ull_to_d(unsigned long long v) { return v; }
unsigned long long f_to_ull(float f) { return (unsigned long long)f; }
float f_negzero(void) { return -0.0f; }
float f_select(int c, float a, float b) { return c ? a : b; }
float f_accumulate(const float *p, int n) {
    float s = 0;
    for (int i = 0; i < 3; i++)
        s += p[i] * (float)n;
    return s;
}
float f_interp(unsigned i, float t) {
    float a = f_table[i & 1], b = f_table[(i & 1) + 1];
    return a + (b - a) * t;
}
unsigned f_bits(float f) {
    union {
        float f;
        unsigned u;
    } v;
    v.f = f;
    return v.u;
}
float f_from_bits(unsigned u) {
    union {
        float f;
        unsigned u;
    } v;
    v.u = u;
    return v.f;
}
int f_signbit(float f) {
    union {
        float f;
        unsigned u;
    } v = {f};
    return v.u >> 31;
}
float f_step(float x, float edge) { return x < edge ? 0.0f : 1.0f; }
float f_deadband(float x) {
    if (x > -0.05f && x < 0.05f)
        return 0.0f;
    return x;
}
int f_quantise(float x) {
    float y = x * 255.0f + 0.5f;
    if (y < 0.0f)
        y = 0.0f;
    if (y > 255.0f)
        y = 255.0f;
    return (int)y;
}
float pid_step(float *integ, float err, float kp, float ki) {
    *integ += err * ki;
    if (*integ > 100.0f)
        *integ = 100.0f;
    return kp * err + *integ;
}
double d_horner(double x) { return ((0.5 * x - 1.25) * x + 3.0) * x - 7.0; }
float f_mixed_prec(float a, double b) { return a * b; }
double d_from_floats(float a, float b) { return (double)a * b; }
