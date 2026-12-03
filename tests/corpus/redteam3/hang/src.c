extern int ext(int);
int G; volatile int V;
#define MMIO (*(volatile int *)0x40000000)
void h1(void) { G = 1; for (;;) {} }
void h2(void) { V = 1; for (;;) {} }
void h3(void) { MMIO = 1; for (;;) {} }
void h4(void) { G = 1; for (;;) {} }
int h5(int x) { return x + 1; }
int h6(int x) { if (x) for (;;) {} return 1; }
void h7(void) { ext(1); for (;;) {} }
void h8(void) { G = 1; for (;;) {} }
void h9(void) { G = 1; for (;;) {} }
