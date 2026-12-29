/* Types the model reads alike and C does not: a pointer to a `const` type and one to the
   type without it, plain `char` and `unsigned char`, `long double` and `double`.  With
   WRONG, what each function returns where they are one type: the first association
   listed, and 1 or 0 for `__builtin_types_compatible_p` as the model's types say. */
struct S {
    int m;
    const char *name;
    char buf[4];
};
struct P {
    int k;
};
const char *get(void);

#ifdef WRONG
int pc(const int *p) { (void)p; return 2; }
int same(void) { return 1; }
int plain(char *s) { (void)s; return 1; }
int ld(long double x) { (void)x; return 1; }
int str(void) { return 1; }
int member(struct S *s) { (void)s; return 1; }
int addr(const struct S *s) { (void)s; return 1; }
int idx(char *const *v) { (void)v; return 1; }
int call(void) { return 1; }
int proto(void) { return 0; }
int bound(void) { return 0; }
int param(const struct P y) { (void)y; return 1; }
int local_static(void) { return 1; }
int alike(int c, char *p, char *q) { (void)c; (void)p; (void)q; return 1; }
#else
int pc(const int *p) { return _Generic(p, int *: 2, const int *: 1); }
int same(void) { return __builtin_types_compatible_p(const int *, int *); }
int plain(char *s) { return _Generic(s, unsigned char *: 1, char *: 2, signed char *: 3); }
int ld(long double x) { return _Generic(x, double: 1, long double: 2); }
int str(void) { return _Generic("a", const char *: 1, char *: 2); }
int member(struct S *s) { return _Generic(s->name, char *: 1, const char *: 2); }
int addr(const struct S *s) { return _Generic(&s->m, int *: 1, const int *: 2); }
int idx(char *const *v) { return _Generic(v[0], const char *: 1, char *: 2); }
int call(void) { return _Generic(get(), char *: 1, const char *: 2); }
int proto(void) { return __builtin_types_compatible_p(int (*)(void), int (*)()); }
int bound(void) { return __builtin_types_compatible_p(int[], int[3]); }
int param(const struct P y) { return _Generic(&y.k, int *: 1, const int *: 2); }
int local_static(void)
{
    static const char *names[2];
    return _Generic(names[0], char *: 1, const char *: 2);
}
int alike(int c, char *p, char *q) { return _Generic(c ? p : q, unsigned char *: 1, char *: 2); }
#endif

/* Followed through a typedef, a dereference and a product: 32. */
int through(double x, const char **pp, int n)
{
    typedef const char *text;
    text t = *pp;
    return _Generic(x * n, float: 1, long double: 2, default: 3) * 10 + _Generic(t, char *: 1, const char *: 2);
}

/* Not followed through a conditional expression: which of the two is selected is not
   known.  One association alone that can be the one, and nothing by default: that one. */
int unfollowed(int c, int *p, const int *q) { return _Generic(c ? p : q, int *: 1, const int *: 2); }
int only(int c, int *p, const int *q) { return _Generic(c ? p : q, const int *: 2, long *: 5); }

/* A parameter declared as an array with a qualifier between the brackets is a pointer so
   qualified, which is not kept. */
int bracket(int y[const 3]) { return _Generic(&y, int **: 1, int *const *: 2); }

/* Two enumerated types are two types, and which one a type is is not kept. */
enum E { A };
enum F { B };
int enums(void) { return __builtin_types_compatible_p(enum E, enum F); }

/* An association with a qualified type is selected by no compiler that converts the
   controlling expression to its value, and by one that does not. */
int qualified(const int ci) { return _Generic(ci, const int: 1, default: 2); }

int main(void) { return 0; }
