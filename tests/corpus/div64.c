/* 64-bit division and remainder by constants: compilers expand these inline (multiply-high
 * by a reciprocal built from umull/umlal, or the sum of the 32-bit halves for divisors of
 * 2^32 - 1) or call __aeabi_uldivmod / __aeabi_ldivmod. */
typedef unsigned long long u64;
typedef long long s64;

u64 ud64_7(u64 x) { return x / 7; }
u64 ud64_10(u64 x) { return x / 10; }
u64 ud64_100(u64 x) { return x / 100; }
u64 ud64_1000(u64 x) { return x / 1000; }
u64 ud64_3600(u64 x) { return x / 3600; }
u64 ud64_1e6(u64 x) { return x / 1000000; }
u64 ud64_1e9(u64 x) { return x / 1000000000; }
u64 ud64_big(u64 x) { return x / 0x123456789ull; }
u64 um64_7(u64 x) { return x % 7; }
u64 um64_1000(u64 x) { return x % 1000; }
u64 um64_1e9(u64 x) { return x % 1000000000; }
unsigned um64_10_32(u64 x) { return (unsigned)(x % 10); }

s64 sd64_3(s64 x) { return x / 3; }
s64 sd64_10(s64 x) { return x / 10; }
s64 sd64_1000(s64 x) { return x / 1000; }
s64 sd64_m7(s64 x) { return x / -7; }
s64 sm64_10(s64 x) { return x % 10; }
s64 sm64_1000(s64 x) { return x % 1000; }

/* Typical uses: time conversions and decimal formatting. */
unsigned us_to_s(u64 us) { return (unsigned)(us / 1000000u); }
u64 ns_to_ms(u64 ns) { return ns / 1000000u; }
unsigned last_digit(u64 v) { return (unsigned)(v % 10u); }
u64 ticks_to_us(u64 ticks) { return ticks * 1000u / 32768u; }
