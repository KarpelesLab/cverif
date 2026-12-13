/* Callers of 64-bit division (#135): the compiler calls __aeabi_uldivmod / __aeabi_ldivmod
 * for them on cores without a 64-bit divide. */
typedef unsigned long long u64;
typedef long long i64;

#ifdef PAD
/* (More code before the callers: the routines linked after them move.) */
unsigned pad(unsigned a, unsigned b) { return a * 7 + (b ^ a) * 13 - (a >> 3) + b * 5; }
#endif

u64 udiv64(u64 a, u64 b) { return a / b; }
u64 umod64(u64 a, u64 b) { return a % b; }
i64 sdiv64(i64 a, i64 b) { return a / b; }
i64 smod64(i64 a, i64 b) { return a % b; }
unsigned us_ms(u64 t) { return (unsigned)(t / 1000); }

/* The high register of the widened divisor is a copy of its sign bit in every position. */
unsigned short scaled_div(int pos, int len) { return (unsigned short)(1000 * (i64)pos / len); }

void _start(void) { for (;;); }
