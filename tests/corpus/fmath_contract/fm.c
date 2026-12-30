/* fabs, fmax and fmin, with their float and long double forms, as a C library has them
 * without source in the program: right ones of several shapes (-DSHAPE=n), which choose
 * differently where C11 leaves the result open, and wrong ones (-DBAD=n).
 *
 * Built -ffreestanding -fno-builtin: a comparison is the processor's (or the run-time
 * library's routine on a core without the unit), not a call of the function being defined.
 */
typedef unsigned int u32;
typedef unsigned long long u64;

static inline u32 bitsf(float x) { union { float f; u32 u; } v; v.f = x; return v.u; }
static inline float fromf(u32 u) { union { float f; u32 u; } v; v.u = u; return v.f; }
static inline u64 bitsd(double x) { union { double f; u64 u; } v; v.f = x; return v.u; }
static inline double fromd(u64 u) { union { double f; u64 u; } v; v.u = u; return v.f; }
static inline u64 bitsl(long double x) { union { long double f; u64 u; } v; v.f = x; return v.u; }
static inline long double froml(u64 u) { union { long double f; u64 u; } v; v.u = u; return v.f; }

#ifndef SHAPE
#define SHAPE 0
#endif
#ifndef BAD
#define BAD 0
#endif

#define MAGF 0x7fffffffu
#define INFF 0x7f800000u
#define MAGD 0x7fffffffffffffffull
#define INFD 0x7ff0000000000000ull
#define NANF(x) ((bitsf(x) & MAGF) > INFF)
#define NAND(x) ((bitsd(x) & MAGD) > INFD)
#define NANL(x) ((bitsl(x) & MAGD) > INFD)

/* A variable of the program a wrong (or merely odd) routine looks at. */
int fm_state;

/* a < b, of two numbers given by their bits: no comparison of the processor's or of the
 * run-time library's. */
static inline int lessf(u32 a, u32 b) {
    u32 ma = a & MAGF, mb = b & MAGF;
    if ((ma | mb) == 0) return 0;
    if ((a ^ b) >> 31) return a >> 31;
    return (a >> 31) ? ma > mb : ma < mb;
}
static inline int lessd(u64 a, u64 b) {
    u64 ma = a & MAGD, mb = b & MAGD;
    if ((ma | mb) == 0) return 0;
    if ((a ^ b) >> 63) return (int)(a >> 63);
    return (a >> 63) ? ma > mb : ma < mb;
}

/* ---- fabs ---- */

float fabsf(float x) {
#if BAD == 20          /* the sign of a NaN is kept: C11 does not say which NaN */
    u32 u = bitsf(x);
    return (u & MAGF) > INFF ? x : fromf(u & MAGF);
#elif BAD == 21        /* -0 is returned as it is (F.10.4.2) */
    return x < 0 ? -x : x;
#elif BAD == 22        /* -inf is returned as it is (F.10.4.2) */
    u32 u = bitsf(x);
    return u == 0xff800000u ? x : fromf(u & MAGF);
#elif BAD == 23        /* a number for a quiet NaN (F.10 p11) */
    u32 u = bitsf(x) & MAGF;
    return u > INFF ? 0.0f : fromf(u);
#elif BAD == 24        /* one subnormal keeps its sign (7.12.7.2) */
    u32 u = bitsf(x);
    return u == 0x80000001u ? x : fromf(u & MAGF);
#elif BAD == 25        /* a number for a signalling NaN: Annex F does not define it (F.2.1) */
    u32 u = bitsf(x) & MAGF;
    return (u > INFF && !(u & 0x00400000u)) ? 1.0f : fromf(u);
#else
    return fromf(bitsf(x) & MAGF);
#endif
}

double fabs(double x) {
#if BAD == 21
    return x < 0 ? -x : x;
#else
    return fromd(bitsd(x) & MAGD);
#endif
}

long double fabsl(long double x) {
#if BAD == 26          /* -0 is returned as it is */
    return x < 0 ? -x : x;
#else
    return froml(bitsl(x) & MAGD);
#endif
}

/* ---- fmax ---- */

float fmaxf(float x, float y) {
#if BAD == 1           /* the NaN argument, not the number (F.10.9.2) */
    if (NANF(x)) return x;
    if (NANF(y)) return x;
    return x > y ? x : y;
#elif BAD == 2         /* neither zero for the two zeros (7.12.12.2) */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (x == 0 && y == 0 && bitsf(x) != bitsf(y)) return fromf(1);
    return x > y ? x : y;
#elif BAD == 3         /* fmin */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    return x < y ? x : y;
#elif BAD == 4         /* wrong for one infinity */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (bitsf(x) == INFF) return y;
    return x > y ? x : y;
#elif BAD == 5         /* wrong for one subnormal */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (bitsf(y) == 0x00000001u) return x;
    return x > y ? x : y;
#elif BAD == 6         /* right: which of two equal arguments, a variable of the program says */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (x == y) return fm_state ? x : y;
    return x > y ? x : y;
#elif BAD == 7         /* a number for two NaNs (F.10.9.2) */
    if (NANF(x)) return NANF(y) ? 0.0f : y;
    if (NANF(y)) return x;
    return x > y ? x : y;
#elif BAD == 8         /* right, and it counts its calls: the library's function stores nothing */
    fm_state++;
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    return x > y ? x : y;
#elif SHAPE == 1       /* the body C11 F.10.9.2 gives: the first argument where they are equal */
    return (x >= y || y != y) ? x : y;
#elif SHAPE == 2       /* likewise, with one test of a NaN */
    if (x != x) return y;
    return x < y ? y : x;
#elif SHAPE == 3       /* +0 above -0, as IEEE 754's maxNum */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (x == y) return fromf(bitsf(x) & bitsf(y));
    return x > y ? x : y;
#elif SHAPE == 4       /* the compiler's own: an instruction where the unit has one */
    return __builtin_fmaxf(x, y);
#elif SHAPE == 5       /* by the bits alone */
    u32 a = bitsf(x), b = bitsf(y);
    if ((a & MAGF) > INFF) return y;
    if ((b & MAGF) > INFF) return x;
    return lessf(a, b) ? y : x;
#else                  /* the second argument where they are equal */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    return x > y ? x : y;
#endif
}

double fmax(double x, double y) {
#if BAD == 1
    if (NAND(x)) return x;
    if (NAND(y)) return x;
    return x > y ? x : y;
#elif BAD == 10        /* neither zero for the two zeros */
    if (NAND(x)) return y;
    if (NAND(y)) return x;
    if (x == 0 && y == 0 && bitsd(x) != bitsd(y)) return fromd(1);
    return x > y ? x : y;
#elif SHAPE == 1
    return (x >= y || y != y) ? x : y;
#elif SHAPE == 2
    if (x != x) return y;
    return x < y ? y : x;
#elif SHAPE == 4
    return __builtin_fmax(x, y);
#elif SHAPE == 5
    u64 a = bitsd(x), b = bitsd(y);
    if ((a & MAGD) > INFD) return y;
    if ((b & MAGD) > INFD) return x;
    return lessd(a, b) ? y : x;
#else
    if (NAND(x)) return y;
    if (NAND(y)) return x;
    return x > y ? x : y;
#endif
}

long double fmaxl(long double x, long double y) {
#if BAD == 27          /* fminl */
    if (NANL(x)) return y;
    if (NANL(y)) return x;
    return x < y ? x : y;
#elif SHAPE == 5
    u64 a = bitsl(x), b = bitsl(y);
    if ((a & MAGD) > INFD) return y;
    if ((b & MAGD) > INFD) return x;
    return lessd(a, b) ? y : x;
#else
    if (NANL(x)) return y;
    if (NANL(y)) return x;
    return x > y ? x : y;
#endif
}

/* ---- fmin ---- */

float fminf(float x, float y) {
#if BAD == 9           /* fmax */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    return x > y ? x : y;
#elif BAD == 11        /* wrong for one subnormal */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (bitsf(x) == 0x80000001u) return y;
    return x < y ? x : y;
#elif BAD == 12        /* the NaN argument, not the number (F.10.9.3) */
    if (NANF(y)) return y;
    if (NANF(x)) return y;
    return x < y ? x : y;
#elif SHAPE == 1
    return (x <= y || y != y) ? x : y;
#elif SHAPE == 2
    if (x != x) return y;
    return y < x ? y : x;
#elif SHAPE == 3       /* -0 below +0, as IEEE 754's minNum */
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    if (x == y) return fromf(bitsf(x) | bitsf(y));
    return x < y ? x : y;
#elif SHAPE == 4
    return __builtin_fminf(x, y);
#elif SHAPE == 5
    u32 a = bitsf(x), b = bitsf(y);
    if ((a & MAGF) > INFF) return y;
    if ((b & MAGF) > INFF) return x;
    return lessf(b, a) ? y : x;
#else
    if (NANF(x)) return y;
    if (NANF(y)) return x;
    return x < y ? x : y;
#endif
}

double fmin(double x, double y) {
#if BAD == 13          /* wrong for one infinity */
    if (NAND(x)) return y;
    if (NAND(y)) return x;
    if (bitsd(y) == 0xfff0000000000000ull) return x;
    return x < y ? x : y;
#elif SHAPE == 1
    return (x <= y || y != y) ? x : y;
#elif SHAPE == 2
    if (x != x) return y;
    return y < x ? y : x;
#elif SHAPE == 4
    return __builtin_fmin(x, y);
#elif SHAPE == 5
    u64 a = bitsd(x), b = bitsd(y);
    if ((a & MAGD) > INFD) return y;
    if ((b & MAGD) > INFD) return x;
    return lessd(b, a) ? y : x;
#else
    if (NAND(x)) return y;
    if (NAND(y)) return x;
    return x < y ? x : y;
#endif
}

long double fminl(long double x, long double y) {
#if BAD == 28          /* a number for two NaNs */
    if (NANL(x)) return NANL(y) ? 0.0L : y;
    if (NANL(y)) return x;
    return x < y ? x : y;
#elif SHAPE == 5
    u64 a = bitsl(x), b = bitsl(y);
    if ((a & MAGD) > INFD) return y;
    if ((b & MAGD) > INFD) return x;
    return lessd(b, a) ? y : x;
#else
    if (NANL(x)) return y;
    if (NANL(y)) return x;
    return x < y ? x : y;
#endif
}
