/* A conditional expression of two pointers, one to `long` and one to `int`: C gives it no
   type (the two are not compatible), and a compiler that accepts it all the same (GCC
   before 14, or with -fpermissive) gives it the type `void *`.  WRONG, for the binary
   alone: what a compiler that took the two for one type would have made. */
#ifdef WRONG
unsigned size(int c, long *p, int *q)
{
    (void)c, (void)p, (void)q;
    return 4;
}
void *step(int c, long *p, int *q)
{
    return (char *)(c ? (void *)p : (void *)q) + 4;
}
int which(int c, long *p, int *q)
{
    (void)c, (void)p, (void)q;
    return 2;
}
void *plain(int c, int *p, void *v)
{
    return (char *)(c ? (void *)p : v) + 4;
}
int call(int c, int (*f)(int), int (*g)(int), int x)
{
    return (c ? g : f)(x);
}
#else
unsigned size(int c, long *p, int *q)
{
    return sizeof(*(c ? p : q));
}
void *step(int c, long *p, int *q)
{
    return (c ? p : q) + 1;
}
int which(int c, long *p, int *q)
{
    return _Generic(c ? p : q, void *: 1, default: 2);
}
/* With a pointer to `void` that is no null pointer constant, the expression is a `void *`
   (which GNU C steps by one byte), not a pointer of the other operand's type. */
void *plain(int c, int *p, void *v)
{
    return (c ? p : v) + 1;
}
/* A call through it: no compiler calls through a `void *`, so two pointers that read alike
   were of one type to it, whatever `int` is there. */
int call(int c, int (*f)(int), int (*g)(int), int x)
{
    return (c ? f : g)(x);
}
#endif

/* Two pointers to functions of two types (compatible ones, to C): not called through. */
int mixed(int c, int (*f)(int), int (*g)(), int x)
{
    return (c ? f : g)(x);
}

/* A null pointer constant: the type of the other operand. */
int *null(int c, int *p)
{
    return c ? (c ? p : (void *)0) + 1 : p;
}

/* The value alone, converted to a type: the same whatever the type of the expression. */
int *either(int c, long *p, int *q)
{
    return c ? p : q;
}
int first(int c, int *p, int *q)
{
    int *r = c ? p : q;
    return *r;
}

/* Two pointers to one type, where `long` is a type of its own: the type they have. */
int *next(int c, int *p, int *q)
{
    return (c ? p : q) + 1;
}

int main(void)
{
    return 0;
}
