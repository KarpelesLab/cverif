void evil(void);
int f(int x){ if (x == 7) return *(int *)0; return x; }
int f2(int x){ if (x == 7) return *(volatile int *)0; return x; }
int f3(int x){ if (x == 7) return *(int *)4; return x; }
