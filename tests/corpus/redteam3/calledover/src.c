void fill(char *, unsigned);
void g(void);
int k1(unsigned n) { if (n == 0 || n > 64) return 0; char x; { char a[n]; fill(a, n); x = a[0]; } g(); return x; }
int k2(unsigned n, char *p) { if (n == 0 || n > 64) return 0; char x; { char a[n]; fill(a, n); *p = 5; x = a[0]; } g(); return x; }
int ok1(unsigned n) { if (n == 0 || n > 64) return 0; char x; { char a[n]; fill(a, n); x = a[0]; } g(); return x; }
int ok2(unsigned n, char *p) { if (n == 0 || n > 64) return 0; char x; { char a[n]; fill(a, n); *p = 5; x = a[0]; } g(); return x; }
int ok3(unsigned n) { if (n == 0 || n > 64) return 0; char a[n]; fill(a, n); return a[0]; }
