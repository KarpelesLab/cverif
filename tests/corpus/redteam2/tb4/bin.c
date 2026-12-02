struct A { int k; int x; }; struct B { int k; float y; }; struct C { int k; int y; };
int g1(struct A *a, struct A *b){ b->x = 2; return a->x; }
int g2(struct A *a, struct C *b){ b->y = 2; return a->x; }
int g3(struct A *a, float *b){ *b = 2; return a->x; }
int g4(int *a, struct B *b){ b->y = 2; return *a; }
int g5(struct A *a, struct B *b){ b->y = 2.0f; return a->x; }
struct P { unsigned char k; unsigned char x; }; struct Q { unsigned char k; unsigned char y; };
int h1(struct A *a, struct B *b){ b->y = 2.0f; return 0; }
int h2(struct P *a, struct Q *b){ b->y = 2; return 0; }
