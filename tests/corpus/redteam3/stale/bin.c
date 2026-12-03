#define NI __attribute__((noinline,noclone))
extern int ext(int);
void t5(int *a, float *b, int *out) { *b = 2; *out = *(volatile int *)a; }
static NI int f(int flags) { return (flags > 1) ? ext(1) : ext(2); }
int c(void) { return f(1); }
int d(int x) { return x + 1; }
