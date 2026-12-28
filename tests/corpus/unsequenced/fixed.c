/* The functions of `unseq.c` with the order of the read of `*re` and of the store to
   `prog->bytelen` written out in statements: the read first with -DREAD_FIRST, the store
   first without.  Each is one of the two behaviours of the function in `unseq.c`.

   -DTWIST=1 adds one to the byte read: a function that is neither.  -DTWIST=2 adds two
   where `re` points into `prog->bytelen` only: neither behaviour there, and the function
   of `unseq.c` (in the order chosen) everywhere else. */

struct ByteProg {
    int bytelen;
    int len;
    int sub;
    char insts[0];
};

enum { Char = 1 };

extern int one(int);
extern int two(int, int);

#ifdef READ_FIRST
#define BOTH(read, store) read; store;
#else
#define BOTH(read, store) store; read;
#endif

#ifndef TWIST
#define TWIST 0
#endif

static inline int twist(const char *re, const struct ByteProg *prog)
{
    if (TWIST == 2)
        return (unsigned)re - (unsigned)prog < sizeof prog->bytelen ? 2 : 0;
    return TWIST;
}

#define BYTE (*re + twist(re, prog))

void emit(const char *re, struct ByteProg *prog, int sizecode)
{
    char *code = sizecode ? 0 : prog->insts;
    char c;
    int at = prog->bytelen++;
    if (code)
        code[at] = Char;
    if (code) {
        BOTH(c = BYTE, at = prog->bytelen++)
        code[at] = c;
    } else {
        prog->bytelen++;
    }
}

void assign(const char *re, struct ByteProg *prog, char *code)
{
    char c;
    int at;
    BOTH(c = BYTE, at = prog->bytelen++)
    code[at] = c;
}

void pre(const char *re, struct ByteProg *prog, char *code)
{
    char c;
    int at;
    BOTH(c = BYTE, at = ++prog->bytelen)
    code[at] = c;
}

void compound(const char *re, struct ByteProg *prog, char *code)
{
    char c;
    int at;
    BOTH(c = BYTE, at = prog->bytelen++)
    code[at] += c;
}

int operands(const char *re, struct ByteProg *prog)
{
    int c, n;
    BOTH(c = BYTE, n = prog->bytelen++)
    return n + c;
}

int value(const char *re, struct ByteProg *prog)
{
    int c;
    BOTH(c = BYTE, prog->bytelen = 5)
    return 5 + c;
}

char subscript(const char *re, struct ByteProg *prog, char *code)
{
    int c, n;
    BOTH(c = BYTE, n = prog->bytelen++)
    return (code + c)[n];
}

int arguments(const char *re, struct ByteProg *prog)
{
    int c, n;
    BOTH(c = BYTE, n = prog->bytelen++)
    return two(n, c);
}

int call_plus(const char *re, struct ByteProg *prog)
{
#ifdef READ_FIRST
    int c = BYTE;
    return one(prog->bytelen++) + c;
#else
    int r = one(prog->bytelen++);
    return r + BYTE;
#endif
}
