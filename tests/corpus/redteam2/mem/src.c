int G, G2; int *P;
int g(void){ return G + G2; }
int gp(void){ return *P; }
struct S { int a, b; };
int gs(int *p){ return p[1]; }
int f1(void){ G = 1; return g(); }
int f2(void){ int x = 5; P = &x; int r = gp(); P = 0; return r; }
int f3(void){ struct S s = {1, 2}; return gs(&s.a); }
int f4(int v){ G = v; int r = g(); G2 = v; return r; }
