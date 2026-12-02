void use(int *);
void f(unsigned n){ int *p = __builtin_alloca(n); *p = 1; use(p); int *q = __builtin_alloca(n); *q = 2; use(q); }
void f2(unsigned n){ for (int i = 0; i < 2; i++) { int v[n]; v[0] = i; use(v); } }
