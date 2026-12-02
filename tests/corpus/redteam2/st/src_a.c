static __attribute__((noinline)) int g(int x){ return x + 1; }
int fa(int x){ return g(x) * 2; }
