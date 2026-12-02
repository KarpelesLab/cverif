union U { int i; float f; };
int f(union U *u){ u->f = 2.0f; return u->i; }
int f2(int *ip, float *fp){ *fp = 2.0f; return *ip; }
int f3(int *ip, unsigned char *cp){ *cp = 2; return *ip; }
struct A { int x; }; struct B { int x; };
int f4(struct A *a, struct B *b){ b->x = 2; return a->x; }
int f5(void *m){ int *ip = m; float *fp = m; float t = *fp; *fp = 2.0f; int v = *ip; return v + (int)t; }
