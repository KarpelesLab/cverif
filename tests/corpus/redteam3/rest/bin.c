#define NI __attribute__((noinline,noclone))
extern int ext(int);
static NI int f(int flags) { return (flags > 1) ? ext(1) : ext(2); }
int deep(int n) { return n ? deep(n - 1) + f(7) : f(1); }
static NI int g(int flags) { return (flags > 1) ? ext(3) : ext(4); }
float fl(float a, float b) { return a * b + g(4); }
