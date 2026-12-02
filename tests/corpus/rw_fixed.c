/* Fixed-point arithmetic, control loops and table interpolation. */
#include "rw_common.h"

typedef int16_t q15_t;
typedef int32_t q16_16_t;

#define Q15_ONE 0x7fff
#define Q16_ONE 0x10000

static inline int32_t sat16(int32_t v) { return v > 32767 ? 32767 : v < -32768 ? -32768 : v; }

q15_t q15_add(q15_t a, q15_t b) { return (q15_t)sat16((int32_t)a + b); }
q15_t q15_sub(q15_t a, q15_t b) { return (q15_t)sat16((int32_t)a - b); }
q15_t q15_mul(q15_t a, q15_t b) { return (q15_t)sat16(((int32_t)a * b + 0x4000) >> 15); }
q15_t q15_neg(q15_t a) { return a == INT16_MIN ? INT16_MAX : (q15_t)-a; }
q15_t q15_abs(q15_t a) { return a < 0 ? q15_neg(a) : a; }

q16_16_t q16_mul(q16_16_t a, q16_16_t b) { return (q16_16_t)(((int64_t)a * b) >> 16); }
q16_16_t q16_from_int(int16_t v) { return (q16_16_t)v * Q16_ONE; }
int32_t q16_round(q16_16_t v) { return (v + 0x8000) >> 16; }
q16_16_t q16_lerp(q16_16_t a, q16_16_t b, uint16_t t) {
    return a + (q16_16_t)(((int64_t)(b - a) * t) >> 16);
}

uint32_t sat_add_u32(uint32_t a, uint32_t b) {
    uint32_t s = a + b;
    return s < a ? UINT32_MAX : s;
}
uint32_t sat_sub_u32(uint32_t a, uint32_t b) { return a > b ? a - b : 0; }
int32_t sat_add_i32(int32_t a, int32_t b) {
    int64_t s = (int64_t)a + b;
    if (s > INT32_MAX)
        return INT32_MAX;
    if (s < INT32_MIN)
        return INT32_MIN;
    return (int32_t)s;
}
uint8_t sat_u8(int v) { return (uint8_t)CLAMP(v, 0, 255); }
int32_t clamp_i32(int32_t v, int32_t lo, int32_t hi) { return CLAMP(v, lo, hi); }
uint32_t mul_div_u32(uint32_t a, uint32_t b, uint32_t c) { return c ? (uint32_t)((uint64_t)a * b / c) : 0; }
uint16_t scale_u16(uint16_t v, uint8_t percent) { return (uint16_t)((uint32_t)v * percent / 100u); }
int32_t avg_i32(int32_t a, int32_t b) { return (a & b) + ((a ^ b) >> 1); }
uint32_t abs_diff(uint32_t a, uint32_t b) { return a > b ? a - b : b - a; }
int sign_of(int32_t v) { return (v > 0) - (v < 0); }

/* Integer square root, 16 iterations of the digit-by-digit method. */
uint16_t isqrt32(uint32_t x) {
    uint32_t res = 0;
    uint32_t bit = 1u << 30;
    for (int i = 0; i < 16; i++) {
        if (x >= res + bit) {
            x -= res + bit;
            res = (res >> 1) + bit;
        } else {
            res >>= 1;
        }
        bit >>= 2;
    }
    return (uint16_t)res;
}

/* Quarter-wave sine table, 17 points, linear interpolation. */
static const int16_t sine_q[17] = {0,     3212,  6393,  9512,  12539, 15446, 18204, 20787, 23170,
                                   25329, 27245, 28898, 30273, 31356, 32137, 32609, 32767};

int16_t sin_q15(uint16_t phase) {
    unsigned quadrant = phase >> 14;
    unsigned pos = phase & 0x3fff;
    if (quadrant & 1)
        pos = 0x4000 - pos;
    unsigned idx = pos >> 10;
    unsigned frac = pos & 0x3ff;
    int32_t a = sine_q[idx];
    int32_t b = idx < 16 ? sine_q[idx + 1] : sine_q[16];
    int32_t v = a + (((b - a) * (int32_t)frac) >> 10);
    return (int16_t)((quadrant & 2) ? -v : v);
}

/* Thermistor-style lookup with clamping at both ends. */
static const struct {
    uint16_t adc;
    int16_t temp;
} cal[] = {{100, -400}, {300, -100}, {600, 250}, {900, 600}, {1000, 850}};

int16_t adc_to_temp(uint16_t adc) {
    if (adc <= cal[0].adc)
        return cal[0].temp;
    for (unsigned i = 1; i < ARRAY_SIZE(cal); i++) {
        if (adc <= cal[i].adc) {
            int32_t span = cal[i].adc - cal[i - 1].adc;
            int32_t rise = cal[i].temp - cal[i - 1].temp;
            return (int16_t)(cal[i - 1].temp + rise * (adc - cal[i - 1].adc) / span);
        }
    }
    return cal[ARRAY_SIZE(cal) - 1].temp;
}

/* ---- PID controller in integers ---- */

typedef struct {
    int16_t kp, ki, kd; /* Q8 gains */
    int32_t integral;
    int16_t prev_error;
    int16_t out_min, out_max;
} pid_t;

int16_t pid_update(pid_t *pid, int16_t setpoint, int16_t measured) {
    int32_t error = (int32_t)setpoint - measured;
    error = CLAMP(error, -32768, 32767);
    int32_t integral = pid->integral + error;
    integral = CLAMP(integral, -100000, 100000);
    int32_t deriv = error - pid->prev_error;
    int32_t out = (pid->kp * error + pid->ki * integral + pid->kd * deriv) >> 8;
    if (out > pid->out_max) {
        out = pid->out_max;
    } else if (out < pid->out_min) {
        out = pid->out_min;
    } else {
        pid->integral = integral; /* anti-windup: only integrate when not saturated */
    }
    pid->prev_error = (int16_t)error;
    return (int16_t)out;
}

void pid_reset(pid_t *pid) {
    pid->integral = 0;
    pid->prev_error = 0;
}

/* Exponential moving average with a shift, and a 4-tap boxcar. */
int32_t ema_update(int32_t *state, int16_t sample, unsigned shift) {
    shift &= 7;
    *state += ((int32_t)sample * 256 - *state) >> shift;
    return *state >> 8;
}

typedef struct {
    int16_t taps[4];
    uint8_t pos;
} boxcar_t;

int16_t boxcar_push(boxcar_t *f, int16_t sample) {
    f->taps[f->pos & 3] = sample;
    f->pos = (uint8_t)((f->pos + 1) & 3);
    return (int16_t)((f->taps[0] + f->taps[1] + f->taps[2] + f->taps[3]) / 4);
}

/* Duty cycle to compare value with rounding. */
uint16_t pwm_compare(uint16_t period, uint8_t duty_percent) {
    if (duty_percent >= 100)
        return period;
    return (uint16_t)(((uint32_t)period * duty_percent + 50) / 100);
}

/* millivolts from a 12-bit ADC reading with a 3300 mV reference */
uint16_t adc_to_mv(uint16_t raw) { return (uint16_t)(((uint32_t)(raw & 0xfff) * 3300u + 2048u) >> 12); }
int16_t deadband(int16_t v, int16_t width) { return (v > -width && v < width) ? 0 : v; }
