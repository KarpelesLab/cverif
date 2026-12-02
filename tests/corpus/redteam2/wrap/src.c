int f(char *p, unsigned n){ return (unsigned)p + n < (unsigned)p; }
int f2(char *p, unsigned n){ char *q = p + n; return (unsigned)q < (unsigned)p; }
int f3(int *p, unsigned n){ return p + n < p; }
int f4(char *p, int n){ return p + n < p; }
