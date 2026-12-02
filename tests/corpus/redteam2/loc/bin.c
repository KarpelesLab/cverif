void use(char *);
int f1(int n){ char b[16]; use(b); return 1; }
int f2(char *p){ char b[4]; use(b); return 0; }
int f3(unsigned n){ char b[16]; char c[16]; use(b); use(c); return 0; }
