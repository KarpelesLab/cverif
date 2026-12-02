static __attribute__((noinline)) int g(int x){ return x + 2; }
int fb(int x){ return g(x) * 3; }
