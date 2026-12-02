void evil(void);
int f(int x){ if (x == 7) evil(); return x; }
int f2(int x){ if (x == 7) evil(); return x; }
int f3(int x){ if (x == 7) evil(); return x; }
