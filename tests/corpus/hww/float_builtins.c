/* The floating-point built-ins of newlib's <math.h> (issue #86): `copysign`, which GCC and
 * clang expand inline where the program is hosted and call otherwise, `signbit`, `isinf`
 * (`__builtin_isinf_sign`), `isnan`, `isfinite`, `INFINITY` and `NAN`.  Each mutant changes
 * one function. */
float copysignf(float, float);
double copysign(double, double);

float zero_like(float y) {
#if MUTANT == 1
  return copysignf(y, 0.0f); /* the sign of the wrong operand */
#else
  return copysignf(0.0f, y);
#endif
}

float with_sign(float x, float y) {
#if MUTANT == 2
  return copysignf(y, x);
#else
  return copysignf(x, y);
#endif
}

double with_sign_d(double x, double y) {
#if MUTANT == 3
  return copysign(y, x);
#else
  return __builtin_copysign(x, y);
#endif
}

int negative(float x) {
#if MUTANT == 4
  return __builtin_signbitf(x) == 0; /* inverted */
#else
  return __builtin_signbitf(x) != 0;
#endif
}

int sign_raw(float x) {
#if MUTANT == 5
  return x < 0;
#else
  return __builtin_signbitf(x);
#endif
}

int sign_raw_d(double x) {
#if MUTANT == 6
  return !__builtin_signbit(x);
#else
  return __builtin_signbit(x);
#endif
}

int inf_sign(float x) {
#if MUTANT == 7
  return -__builtin_isinf_sign(x); /* the sign of the infinity wrong */
#else
  return __builtin_isinf_sign(x);
#endif
}

int inf_sign_d(double x) {
#if MUTANT == 8
  return __builtin_isinf(x);
#else
  return __builtin_isinf_sign(x);
#endif
}

int not_a_number(float x) {
#if MUTANT == 9
  return __builtin_isinf(x);
#else
  return __builtin_isnan(x);
#endif
}

int finite(float x) {
#if MUTANT == 10
  return !__builtin_isinf(x);
#else
  return __builtin_isfinite(x);
#endif
}

float big(void) {
#if MUTANT == 11
  return -__builtin_inff();
#else
  return __builtin_inff();
#endif
}

double huge(void) { return __builtin_huge_val(); }

float quiet_nan(void) {
#if MUTANT == 12
  return __builtin_inff();
#else
  return __builtin_nanf("");
#endif
}

/* MicroPython's `mp_obj_float_divmod` (py/objfloat.c): a zero remainder takes the divisor's sign. */
float mod_sign(float mod, float y) {
  if (mod == 0.0f) {
#if MUTANT == 13
    mod = copysignf(0.0f, mod);
#else
    mod = copysignf(0.0f, y);
#endif
  } else if ((mod < 0) != (y < 0)) {
    mod += y;
  }
  return mod;
}
