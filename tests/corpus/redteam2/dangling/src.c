char *top;
unsigned usage(void) { volatile int d; return top - (char *)&d; }
unsigned usage2(void) { volatile int d; return top - (char *)&d; }
void mark(void) { volatile int d; top = (char *)&d; }
void mark2(void) { volatile int d; top = (char *)&d; }
/* a pointer into a local reaches no further than the local */
void put(unsigned char *dest, unsigned n, unsigned val) {
    const unsigned char *src = (const unsigned char *)&val + n;
    while (n--) *dest++ = *--src;
}
void put2(unsigned char *dest, unsigned n, unsigned val) {
    const unsigned char *src = (const unsigned char *)&val + n;
    while (n--) *dest++ = *--src;
}
