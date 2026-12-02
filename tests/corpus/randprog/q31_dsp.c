/* Q31 fixed-point products: clang compiles these to SMMUL, SMMULR, SMMLA, SMMLS and SMMLSR on
 * Cortex-M4 (DSP extension), which cverif did not decode. */
#include <stdint.h>

int32_t q31_mul(int32_t a, int32_t b) { return (int32_t)(((int64_t)a * b) >> 32); }
int32_t q31_mul_r(int32_t a, int32_t b) { return (int32_t)(((int64_t)a * b + 0x80000000LL) >> 32); }
int32_t q31_mac(int32_t acc, int32_t a, int32_t b) {
    return (int32_t)((((int64_t)acc << 32) + (int64_t)a * b) >> 32);
}
int32_t q31_mls(int32_t acc, int32_t a, int32_t b) {
    return (int32_t)((((int64_t)acc << 32) - (int64_t)a * b) >> 32);
}
int32_t q31_mls_r(int32_t acc, int32_t a, int32_t b) {
    return (int32_t)((((int64_t)acc << 32) - (int64_t)a * b + 0x80000000LL) >> 32);
}
