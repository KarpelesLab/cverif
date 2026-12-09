/* Issue #131: divisions the binary makes through a wrapper of the run-time library's routine
   (`guarded.S`), linked as `__aeabi_uidivmod` and `__aeabi_uidiv`.  The source only writes
   `/` and `%`. */
unsigned char rng_u8(void) { return *(volatile unsigned char *)0x40000000; }
unsigned pick(unsigned n) { unsigned r = rng_u8(); return r % n; }
unsigned split(unsigned a, unsigned b) { return a / b + a % b; }
unsigned quot(unsigned a, unsigned b) { return a / b; }
unsigned scaled(unsigned a) { return a / 10; }
int plain(int a) { return a + 1; }
void _start(void) { for (;;) {} }
