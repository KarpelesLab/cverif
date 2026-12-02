void *memcpy(void *, const void *, unsigned);
char *strcpy(char *, const char *);
void use(char *);
char G[16];
void f(char *d, const char *s, unsigned n){ memcpy(d, s, n); }
void f2(char *d, const char *s){ memcpy(d, s, 8); }
void f3(const char *s, unsigned n){ memcpy(G, s, n); }
void f4(const char *s, unsigned n){ char b[16]; memcpy(b, s, n); use(b); }
void f5(const char *s){ char b[16]; strcpy(b, s); use(b); }
void g3(const char *s, unsigned n){ memcpy(G, s, n); }
void g4(const char *s, unsigned n){ char b[16]; memcpy(b, s, n); use(b); }
void g5(const char *s){ char b[16]; strcpy(b, s); use(b); }
void g6(char *d, const char *s){ memcpy(d, s, 8); }
