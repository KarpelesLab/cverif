/* The fallbacks of builtin.c: what a compiler without the built-ins would have made. */
unsigned bits(unsigned x) { return x & 1; }
unsigned swap(unsigned x) { return x; }
unsigned clamp(unsigned x) { return x; }
int known(void) { return 2; }
