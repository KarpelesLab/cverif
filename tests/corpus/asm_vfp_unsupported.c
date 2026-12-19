/* Operands in floating-point registers that are given no meaning. */

/* A 64-bit integer in a double-precision register. */
long long wide(long long x)
{
    long long r;
    __asm__("vmov.f64 %P0, %P1" : "=w"(r) : "w"(x));
    return r;
}

/* The compiler chooses between a floating-point and a core register. */
float either(float x)
{
    float r;
    __asm__("vabs.f32 %0, %1" : "=t"(r) : "tr"(x));
    return r;
}

/* A double named without %P: GCC writes its low single-precision register (and the low
 * word is read), clang the double-precision one. */
unsigned low_word(double x)
{
    unsigned r;
    __asm__("vmov %0, %1" : "=r"(r) : "w"(x));
    return r;
}

/* The status register. */
unsigned status(void)
{
    unsigned r;
    __asm__("vmrs %0, fpscr" : "=r"(r));
    return r;
}

float plain(float x)
{
    float r;
    __asm__("vabs.f32 %0, %1" : "=t"(r) : "t"(x));
    return r;
}
