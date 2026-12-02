static int S;
void g(void);
void h(void){ S++; }
int f(void){ S = 1; g(); return S; }
