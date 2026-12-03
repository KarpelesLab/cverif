/* A function defined in a header: every translation unit that includes it has its own copy. */
int bar(int);
static __attribute__((noinline)) int twice(int x) { return bar(x) + bar(x + 1); }
