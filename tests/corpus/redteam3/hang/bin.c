extern int ext(int);
int G; volatile int V;
#define MMIO (*(volatile int *)0x40000000)
void h1(void) { *(volatile int *)&G = 2; for (;;) {} }
void h2(void) { V = 2; for (;;) {} }
void h3(void) { MMIO = 2; for (;;) {} }
void h4(void) { ext(3); for (;;) {} }
int h5(int x) { if (x == 7) for (;;) {} return x + 1; }
int h6(int x) { return 1; }
void h7(void) { ext(2); for (;;) {} }
void h8(void) { for (;;) {} }
void h9(void) { *(volatile int *)&G = 1; for (;;) {} }
