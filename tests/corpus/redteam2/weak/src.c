__attribute__((weak)) int g(int x){ return x + 1; }
int f(int x){ return g(x) * 2; }
__attribute__((naked, weak)) void wtick(void){ __asm__("bx lr"); }
int fw(int a){ wtick(); return a; }
int ok(int x){ return g(x) * 2; }
