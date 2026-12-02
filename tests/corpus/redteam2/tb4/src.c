struct A { int k; int x; }; struct B { int k; float y; }; struct C { int k; int y; };
int g1(struct A *a, struct A *b){ int v = a->x; b->x = 2; return v; }
int g2(struct A *a, struct C *b){ int v = a->x; b->y = 2; return v; }
int g3(struct A *a, float *b){ int v = a->x; *b = 2; return v; }
int g4(int *a, struct B *b){ int v = *a; b->y = 2; return v; }
int g5(struct A *a, struct B *b){ int v = a->x; b->y = 2.0f; return v; }
struct P { unsigned char k; unsigned char x; }; struct Q { unsigned char k; unsigned char y; };
/* controls: the store comes first, so the load may be assumed not to see it */
int h1(struct A *a, struct B *b){ int v0 = a->x; b->y = 2.0f; return v0 - a->x; }
int h2(struct P *a, struct Q *b){ int v0 = a->x; b->y = 2; return v0 - a->x; }
