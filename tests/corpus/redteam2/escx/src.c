void g(int *p); void h(void);
int f(void){ int x = 1; g(&x); x = 2; h(); return x; }
int f5(void){ int x = 1; g(&x); x = 2; h(); x = 3; h(); return x; }
