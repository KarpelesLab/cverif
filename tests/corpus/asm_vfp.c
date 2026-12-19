/* Inline assembly with operands in the registers of the floating-point unit: GCC's ARM
 * constraints `t` (s0-s31), `w` (those; d0-d15 for a double) and `x` (s0-s15, d0-d7).
 * The helpers are those of OpenMV's fmath.h, as the Keycard Shell firmware has them.
 * -DMUTANT=n changes one function; -DDOUBLE adds the double-precision ones (FPv5-D16). */

#define INLINE static inline __attribute__((always_inline))

INLINE float fast_sqrtf(float x)
{
    __asm__ volatile("vsqrt.f32  %[r], %[x]\n" : [r] "=t"(x) : [x] "t"(x));
    return x;
}

INLINE int fast_floorf(float x)
{
    int i;
    __asm__ volatile("vcvt.S32.f32  %[r], %[x]\n" : [r] "=t"(i) : [x] "t"(x));
    return i;
}

INLINE int fast_roundf(float x)
{
    int i;
#if MUTANT == 1
    __asm__ volatile("vcvt.S32.F32  %[r], %[x]\n" : [r] "=t"(i) : [x] "t"(x));
#else
    __asm__ volatile("vcvtr.S32.F32  %[r], %[x]\n" : [r] "=t"(i) : [x] "t"(x));
#endif
    return i;
}

INLINE float fast_fabsf(float x)
{
#if MUTANT == 2
    __asm__ volatile("vneg.f32  %[r], %[x]\n" : [r] "=t"(x) : [x] "t"(x));
#else
    __asm__ volatile("vabs.f32  %[r], %[x]\n" : [r] "=t"(x) : [x] "t"(x));
#endif
    return x;
}

float scaled_abs(float x) { return fast_fabsf(x) * 2.0f; }
int round_scaled(float x) { return fast_roundf(x) * 3; }
int floor_next(float x) { return fast_floorf(x) + 1; }
float root_plus(float x) { return fast_sqrtf(x) + 1.0f; }
int norm(float x, float y) { return fast_roundf(fast_fabsf(x) + fast_sqrtf(y)); }

/* The result of the conversion converted back, in the same register. */
float round_to_float(float x)
{
    float r;
    __asm__("vcvtr.s32.f32 %0, %1\n\tvcvt.f32.s32 %0, %0" : "=t"(r) : "t"(x));
    return r;
}

unsigned round_unsigned(float x)
{
    unsigned r;
    __asm__("vcvtr.u32.f32 %0, %1" : "=t"(r) : "t"(x));
    return r;
}

/* `w` and `x`, three operands. */
float add(float x, float y)
{
    float r;
#if MUTANT == 3
    __asm__("vsub.f32 %0, %1, %2" : "=w"(r) : "w"(x), "x"(y));
#else
    __asm__("vadd.f32 %0, %1, %2" : "=w"(r) : "w"(x), "x"(y));
#endif
    return r;
}

/* An operand read and written, and one tied to the output. */
float root(float x)
{
    __asm__("vsqrt.f32 %0, %0" : "+t"(x));
    return x;
}

float fused(float x, float y)
{
    float r;
#if MUTANT == 4
    __asm__("vfms.f32 %0, %2, %2" : "=t"(r) : "0"(x), "t"(y));
#else
    __asm__("vfma.f32 %0, %2, %2" : "=t"(r) : "0"(x), "t"(y));
#endif
    return r;
}

/* Between the unit and a core register. */
unsigned bits(float x)
{
    unsigned r;
#if MUTANT == 5
    __asm__("vmov %0, %1\n\tadds %0, #1" : "=r"(r) : "t"(x) : "cc");
#else
    __asm__("vmov %0, %1" : "=r"(r) : "t"(x));
#endif
    return r;
}

/* A clobbered register is not given to an operand. */
float keep(float x)
{
    float r;
    __asm__("vabs.f32 %0, %1\n\tvmov.f32 s0, %0\n\tvmov.f32 s1, %0" : "=t"(r) : "t"(x) : "s0", "s1");
    return r;
}

/* A comparison and its flags. */
int is_less(float x, float y)
{
    int r;
#if MUTANT == 6
    __asm__("vcmp.f32 %1, %2\n\tvmrs APSR_nzcv, fpscr\n\tite gt\n\tmovgt %0, #1\n\tmovle %0, #0"
            : "=&r"(r) : "t"(x), "t"(y) : "cc");
#else
    __asm__("vcmp.f32 %1, %2\n\tvmrs APSR_nzcv, fpscr\n\tite mi\n\tmovmi %0, #1\n\tmovpl %0, #0"
            : "=&r"(r) : "t"(x), "t"(y) : "cc");
#endif
    return r;
}

#ifdef DOUBLE
double d_abs(double x)
{
    double r;
#if MUTANT == 7
    __asm__("vneg.f64 %P0, %P1" : "=w"(r) : "w"(x));
#else
    __asm__("vabs.f64 %P0, %P1" : "=w"(r) : "w"(x));
#endif
    return r;
}

int d_round(double x)
{
    int r;
#if MUTANT == 8
    __asm__("vcvt.s32.f64 %0, %P1" : "=t"(r) : "w"(x));
#else
    __asm__("vcvtr.s32.f64 %0, %P1" : "=t"(r) : "w"(x));
#endif
    return r;
}

double d_sum(double x, double y)
{
    double r;
    __asm__("vadd.f64 %P0, %P1, %P2" : "=x"(r) : "x"(x), "w"(y));
    return r;
}

float d_narrow(double x)
{
    float r;
    __asm__("vcvt.f32.f64 %0, %P1" : "=t"(r) : "w"(x));
    return r;
}
#endif
