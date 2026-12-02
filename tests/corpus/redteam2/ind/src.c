int ga(int x){ return x + 1; }
int gb(int x){ return x + 2; }
typedef int (*fn)(int);
struct T { fn f; };
int f1(const struct T *t, int x){ return t->f(x); }
int f2(fn p, int x){ return p(x); }
int f3(int c, int x){ fn p = c ? ga : gb; return p(x); }
