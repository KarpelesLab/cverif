int g_alias(int);
static __attribute__((noinline, used)) int g(int x){ return x + 2; }
int fb(int x){ return g_alias(x) * 3; }
