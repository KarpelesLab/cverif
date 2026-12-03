#define NI __attribute__((noinline,noclone))
extern int ext(int);
/* `pub` is another name, with external linkage, for the static `f`: anything may call it. */
static NI int f(int flags) { return (flags & 2) ? ext(1) : ext(2); }
int c(void) { return f(1); }
int pub(int) __attribute__((alias("f")));
static NI int g(int flags) { return (flags & 2) ? ext(3) : ext(4); }
int c2(void) { return g(1); }
