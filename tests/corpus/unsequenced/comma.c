/* A comma operator in an operand of a binary operator: `*re + (prog->bytelen++, prog->len++)`.
   The comma sequences the first store before the second (C11 6.5.17p2); nothing sequences
   the read of `*re` with either (6.5p3), and the evaluations of the two operands may
   interleave.  GCC evaluates what comes before the comma, then the other operand, then the
   rest (`x + (a, b)` as `(a, x + b)`, at every level); clang one operand after the other.

   With -DORDER=n, `plus` has the order written out in statements: 1 the read first, 2 the
   read last, 3 the read between the two stores.  Each is one of the behaviours of the
   expression.  4 is the second store, the read, the first store: not one of them, the
   comma sequences the first store before the second. */

struct ByteProg {
    int bytelen;
    int len;
    int sub;
    char insts[0];
};

#ifndef ORDER
int plus(const char *re, struct ByteProg *prog)
{
    return *re + (prog->bytelen++, prog->len++);
}
#else
int plus(const char *re, struct ByteProg *prog)
{
    int c, n;
#if ORDER == 1
    c = *re;
    prog->bytelen++;
    n = prog->len++;
#elif ORDER == 2
    prog->bytelen++;
    n = prog->len++;
    c = *re;
#elif ORDER == 3
    prog->bytelen++;
    c = *re;
    n = prog->len++;
#else
    n = prog->len++;
    c = *re;
    prog->bytelen++;
#endif
    return c + n;
}
#endif

/* The same in a comparison, in the subscript of a read, and with a comma operator whose
   first operand is one. */
int less(const char *re, struct ByteProg *prog)
{
    return *re < (prog->bytelen = 7, prog->len = 9);
}

char indexed(const char *re, struct ByteProg *prog, const char *t)
{
    return t[*re + (prog->bytelen = 7, prog->len = 3)];
}

int nested(const char *re, struct ByteProg *prog)
{
    return *re - ((prog->bytelen++, prog->len++), prog->sub++);
}
