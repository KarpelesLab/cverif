void use(char *);
int f1(int n){ char b[16]; use(b); return &b[n] >= &b[8]; }
int f2(char *p){ char b[4]; use(b); return p == b; }
int f3(unsigned n){ char b[16]; char c[16]; use(b); use(c); return (unsigned)(&b[n]) == (unsigned)c; }
