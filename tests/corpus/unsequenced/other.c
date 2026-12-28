/* The functions of `seq.c` with the read of `*re` and the store to `prog->bytelen` the
   other way round: the same functions where `re` does not point into `prog->bytelen`, and
   not what C says of `seq.c` where it does. */

struct ByteProg {
    int bytelen;
    int len;
    int sub;
    char insts[0];
};

char comma(const char *re, struct ByteProg *prog)
{
    char c = *re;
    prog->bytelen++;
    return c;
}

int and(const char *re, struct ByteProg *prog)
{
    int n = prog->bytelen;
    char c;
    if (!n) {
        prog->bytelen = 1;
        return 0;
    }
    c = *re;
    prog->bytelen = n + 1;
    return c != 0;
}

int or(const char *re, struct ByteProg *prog)
{
    int n = prog->bytelen;
    char c;
    if (n) {
        prog->bytelen = n + 1;
        return 1;
    }
    c = *re;
    prog->bytelen = 1;
    return c != 0;
}

int cond(const char *re, struct ByteProg *prog)
{
    int n = prog->bytelen;
    char c;
    if (!n) {
        prog->bytelen = 1;
        return 0;
    }
    c = *re;
    prog->bytelen = n + 1;
    return c;
}

int callee(const char *re, struct ByteProg *prog)
{
    int c = *re;
    return prog->bytelen++ + c;
}

int statement(const char *re, struct ByteProg *prog)
{
    int c = *re;
    return prog->bytelen++ + c;
}

int before(const char *re, struct ByteProg *prog)
{
    int n = prog->bytelen++;
    return n + *re;
}

/* (The count stored first, and what the read then finds added to it.) */
void needs(const char *re, struct ByteProg *prog)
{
    unsigned n = prog->bytelen;
    prog->bytelen = n + 1;
    prog->bytelen = n + (unsigned)*re;
}

void needs_plain(const char *re, struct ByteProg *prog)
{
    unsigned n = prog->bytelen;
    prog->bytelen = n + 1;
    prog->bytelen = n + (unsigned)*re;
}
