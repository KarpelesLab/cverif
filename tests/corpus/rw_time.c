/* Time keeping: calendar conversion, uptime in 64 bits, deadlines with wrap-around. */
#include "rw_common.h"

typedef struct {
    uint16_t year;
    uint8_t month, day, hour, minute, second;
} datetime_t;

bool is_leap(uint16_t year) { return (year % 4 == 0 && year % 100 != 0) || year % 400 == 0; }

static const uint8_t days_in_month_tab[12] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};

uint8_t days_in_month(uint16_t year, uint8_t month) {
    if (month < 1 || month > 12)
        return 0;
    if (month == 2 && is_leap(year))
        return 29;
    return days_in_month_tab[month - 1];
}

static const uint16_t days_before_month[12] = {0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334};

uint16_t day_of_year(uint16_t year, uint8_t month, uint8_t day) {
    unsigned m = (unsigned)(month - 1) % 12;
    return (uint16_t)(days_before_month[m] + day + (m >= 2 && is_leap(year)));
}

/* Days since 1970-01-01 for years 1970..2099 (every fourth year is leap in that range). */
uint32_t days_since_epoch(uint16_t year, uint8_t month, uint8_t day) {
    uint32_t y = year - 1970u;
    uint32_t days = y * 365u + (y + 1) / 4;
    unsigned m = (unsigned)(month - 1) % 12;
    days += days_before_month[m];
    if (m >= 2 && (year & 3) == 0)
        days++;
    return days + day - 1;
}

uint32_t to_unix(const datetime_t *dt) {
    return days_since_epoch(dt->year, dt->month, dt->day) * 86400u + dt->hour * 3600u + dt->minute * 60u + dt->second;
}

void split_time_of_day(uint32_t secs, datetime_t *dt) {
    uint32_t tod = secs % 86400u;
    dt->hour = (uint8_t)(tod / 3600u);
    dt->minute = (uint8_t)(tod % 3600u / 60u);
    dt->second = (uint8_t)(tod % 60u);
}

uint8_t weekday(uint32_t days) { return (uint8_t)((days + 4) % 7); } /* 1970-01-01 was a Thursday */

uint32_t ms_to_ticks(uint32_t ms, uint32_t hz) { return (uint32_t)(((uint64_t)ms * hz + 999u) / 1000u); }
uint32_t ticks_to_ms(uint32_t ticks) { return ticks * 1000u / 32768u; }
uint32_t us_to_ms_round(uint32_t us) { return (us + 500u) / 1000u; }

/* Wrap-safe time comparison. */
bool time_after(uint32_t a, uint32_t b) { return (int32_t)(b - a) < 0; }
bool deadline_passed(uint32_t now, uint32_t deadline) { return (int32_t)(now - deadline) >= 0; }
uint32_t time_left(uint32_t now, uint32_t deadline) {
    int32_t d = (int32_t)(deadline - now);
    return d > 0 ? (uint32_t)d : 0;
}

/* ---- 64-bit uptime built from a 32-bit tick and an overflow count ---- */

static volatile uint32_t overflow_count;
#define TICK_REG (*(volatile uint32_t *)0x40005000u)

uint64_t uptime_ticks(void) {
    uint32_t hi = overflow_count;
    uint32_t lo = TICK_REG;
    return (uint64_t)hi << 32 | lo;
}

uint64_t u64_add(uint64_t a, uint64_t b) { return a + b; }
uint64_t u64_mul32(uint32_t a, uint32_t b) { return (uint64_t)a * b; }
uint32_t u64_hi(uint64_t v) { return (uint32_t)(v >> 32); }
uint64_t u64_shl(uint64_t v, unsigned n) { return v << (n & 63); }
uint64_t u64_shr(uint64_t v, unsigned n) { return v >> (n & 63); }
bool u64_less(uint64_t a, uint64_t b) { return a < b; }
int64_t i64_abs_diff(int64_t a, int64_t b) { return a > b ? a - b : b - a; }
uint64_t u64_max(uint64_t a, uint64_t b) { return MAX(a, b); }
uint32_t ticks64_to_seconds(uint64_t ticks) { return (uint32_t)(ticks >> 15); }
uint64_t u64_rotl(uint64_t x, unsigned n) {
    n &= 63;
    return n ? (x << n) | (x >> (64 - n)) : x;
}

/* A stopwatch accumulating in 64 bits. */
typedef struct {
    uint64_t total;
    uint32_t started;
    bool running;
} stopwatch_t;

void sw_start(stopwatch_t *sw, uint32_t now) {
    if (!sw->running) {
        sw->started = now;
        sw->running = true;
    }
}
void sw_stop(stopwatch_t *sw, uint32_t now) {
    if (sw->running) {
        sw->total += (uint32_t)(now - sw->started);
        sw->running = false;
    }
}
uint64_t sw_read(const stopwatch_t *sw, uint32_t now) {
    return sw->running ? sw->total + (uint32_t)(now - sw->started) : sw->total;
}
