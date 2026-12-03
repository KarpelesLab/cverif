#define NI __attribute__((noinline,noclone))
extern int ext(int);
static NI int f(int flags) { return (flags & 2) ? ext(1) : ext(2); }
/* a caller the engine cannot handle (double arithmetic is hard-float unsupported? use recursion) */
int deep(int n) { return n ? deep(n - 1) + f(1) : f(1); }
static NI int g(int flags) { return (flags & 2) ? ext(3) : ext(4); }
float fl(float a, float b) { return a * b + g(1); }
