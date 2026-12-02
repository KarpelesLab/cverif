int G, G2; int *P;
int g(void){ return G + G2; }
int gp(void){ return *P; }
struct S { int a, b; };
int gs(int *p){ return p[1]; }
int f1(void){ G = 1; G2 = 7; return g(); }
int f2(void){ int x = 6; P = &x; int r = gp(); P = 0; return r; }
int f3(void){ struct S s = {1, 3}; return gs(&s.a); }
int f4(int v){ G = v; G2 = v; int r = g(); return r; }
