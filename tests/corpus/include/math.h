/* Minimal <math.h> for compilers that ship no C library headers. */
#ifndef CVERIF_TEST_MATH_H
#define CVERIF_TEST_MATH_H
float fabsf(float);
double fabs(double);
float sqrtf(float);
double sqrt(double);
float fmaf(float, float, float);
double fma(double, double, double);
float fminf(float, float);
double fmin(double, double);
float fmaxf(float, float);
double fmax(double, double);
float truncf(float);
double trunc(double);
float floorf(float);
double floor(double);
float ceilf(float);
double ceil(double);
float roundf(float);
double round(double);
float rintf(float);
double rint(double);
float nearbyintf(float);
double nearbyint(double);
#endif
