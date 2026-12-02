static __attribute__((noinline)) int g(int x){ return x + 1; }
int g_alias(int) __attribute__((alias("g")));
int fa(int x){ return g(x) * 2; }
