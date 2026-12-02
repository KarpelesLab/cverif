int ga(int x){ return x + 1; }
int gb(int x){ return x + 2; }
typedef int (*fn)(int);
struct T { fn f; };
int f1(const struct T *t, int x){ if (t->f == ga) return x + 1; if (t->f == gb) return x + 3; return t->f(x); }
int f2(fn p, int x){ if (p == ga) return gb(x); return p(x); }
int f3(int c, int x){ return c ? gb(x) : ga(x); }
