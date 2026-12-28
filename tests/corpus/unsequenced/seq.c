/* What C does sequence (C11 6.5.13p4, 6.5.14p4, 6.5.15p4, 6.5.17p2, 6.5.2.2p10, 6.5.16p3,
   6.8p4), in expressions that look like those of `unseq.c`: in each function the byte `*re`
   is read after `prog->bytelen` is stored (before it in `before` and `needs`), whatever
   `re` points to.  `other.c` is each function with the two the other way round: another
   function where `re` points into `prog->bytelen`. */

struct ByteProg {
    int bytelen;
    int len;
    int sub;
    char insts[0];
};

/* The comma operator. */
char comma(const char *re, struct ByteProg *prog)
{
    char x;
    x = (prog->bytelen++, *re);
    return x;
}

/* The first operand of `&&`, of `||` and of `?:`. */
int and(const char *re, struct ByteProg *prog)
{
    return prog->bytelen++ && *re;
}

int or(const char *re, struct ByteProg *prog)
{
    return prog->bytelen++ || *re;
}

int cond(const char *re, struct ByteProg *prog)
{
    return prog->bytelen++ ? *re : 0;
}

/* The arguments of a call, and the body of the function called. */
static inline __attribute__((always_inline)) int peek(int n, const char *re)
{
    return n + *re;
}

int callee(const char *re, struct ByteProg *prog)
{
    return peek(prog->bytelen++, re);
}

/* Two statements. */
int statement(const char *re, struct ByteProg *prog)
{
    int n = prog->bytelen++;
    return n + *re;
}

int before(const char *re, struct ByteProg *prog)
{
    int c = *re;
    return prog->bytelen++ + c;
}

/* A read that the value stored is computed from: before the store. */
void needs(const char *re, struct ByteProg *prog)
{
    prog->bytelen += *re;
}

void needs_plain(const char *re, struct ByteProg *prog)
{
    prog->bytelen = prog->bytelen + *re;
}
