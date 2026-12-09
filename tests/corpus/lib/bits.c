/* Callers of libgcc's bit-counting routines: GCC calls them for these built-ins on ARMv6-M. */
int pop(unsigned x) { return __builtin_popcount(x); }
int par(unsigned x) { return __builtin_parity(x); }
int par64(unsigned long long x) { return __builtin_parityll(x); }
int ffs64(long long x) { return __builtin_ffsll(x); }
int sign_bits(int x) { return __builtin_clrsb(x); }
int sign_bits64(long long x) { return __builtin_clrsbll(x); }
int lz64(unsigned long long x) { return x ? __builtin_clzll(x) : 64; }
int tz64(unsigned long long x) { return x ? __builtin_ctzll(x) : 64; }
void _start(void) { for (;;) {} }
