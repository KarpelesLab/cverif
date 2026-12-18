#ifdef WITH_MAY_ALIAS
typedef float __attribute__((may_alias)) fl;
#else
typedef float fl;
#endif
#define NI __attribute__((noinline,noclone))
extern int ext(int);
void t5(int *a, fl *b, int *out) { int v = *a; *b = 2; *out = v; }
static NI int f(int flags) { return (flags & 2) ? ext(1) : ext(2); }
int c(void) { return f(ARG); }
int d(int x) { return x + 1; }
