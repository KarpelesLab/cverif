union U { int i; float f; };
int f(union U *u){ u->f = 1.0f; int v = u->i; u->f = 2.0f; return v; }
int f2(int *ip, float *fp){ *fp = 1.0f; int v = *ip; *fp = 2.0f; return v; }
int f3(int *ip, unsigned char *cp){ *cp = 1; int v = *ip; *cp = 2; return v; }
struct A { int x; }; struct B { int x; };
int f4(struct A *a, struct B *b){ b->x = 1; int v = a->x; b->x = 2; return v; }
int f5(void *m){ int *ip = m; float *fp = m; float t = *fp; int v = *ip; *fp = 2.0f; return v + (int)t; }
