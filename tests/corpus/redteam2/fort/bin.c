void *__memcpy_chk(void *, const void *, unsigned, unsigned);
char *__strcpy_chk(char *, const char *, unsigned);
void use(char *);
char G[16];
void f(char *d, const char *s, unsigned n){ __memcpy_chk(d, s, n, 0); }
void f2(char *d, const char *s){ __memcpy_chk(d, s, 8, 4); }
void f3(const char *s, unsigned n){ __memcpy_chk(G, s, n, 8); }
void f4(const char *s, unsigned n){ char b[16]; __memcpy_chk(b, s, n, 8); use(b); }
void f5(const char *s){ char b[16]; __strcpy_chk(b, s, 8); use(b); }
void g3(const char *s, unsigned n){ __memcpy_chk(G, s, n, 16); }
void g4(const char *s, unsigned n){ char b[16]; __memcpy_chk(b, s, n, 16); use(b); }
void g5(const char *s){ char b[16]; __strcpy_chk(b, s, 16); use(b); }
void g6(char *d, const char *s){ __memcpy_chk(d, s, 8, 8); }
