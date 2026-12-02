void g(int *);
void f(void){ int x = 1; g(&x); }
void f2(unsigned n){ int *p = __builtin_alloca(n * 4); g(p); }
void f3(unsigned n){ int v[n]; g(v); }
