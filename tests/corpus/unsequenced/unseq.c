/* A read and a side effect that C does not sequence (C11 6.5p2-3): in each function the
   byte `*re` is read and `prog->bytelen` is stored in one full expression, neither in an
   operand that is evaluated before the other.  Where `re` points into `prog->bytelen` the
   byte read is the old one or the new one, as the compiler ordered the two: GCC stores
   first in `assign`, clang reads first.  `fixed.c` is each function with the order written
   out, each way.

   `emit` is the end of the `default:` case of `_compilecode` in MicroPython's re1.5
   (extmod/re1.5/compilecode.c), with its macros. */

struct ByteProg {
    int bytelen;
    int len;
    int sub;
    char insts[0];
};

#define PC (prog->bytelen)
#define EMIT(at, byte) (code ? (code[at] = byte) : (at))

enum { Char = 1 };

extern int one(int);
extern int two(int, int);

void emit(const char *re, struct ByteProg *prog, int sizecode)
{
    char *code = sizecode ? 0 : prog->insts;
    EMIT(PC++, Char);
    EMIT(PC++, *re);
}

/* The two sides of an assignment (6.5.16p3). */
void assign(const char *re, struct ByteProg *prog, char *code)
{
    code[prog->bytelen++] = *re;
}

void pre(const char *re, struct ByteProg *prog, char *code)
{
    code[++prog->bytelen] = *re;
}

/* Of a compound assignment: where the object is, and the right side. */
void compound(const char *re, struct ByteProg *prog, char *code)
{
    code[prog->bytelen++] += *re;
}

/* The operands of an operator (6.5p3). */
int operands(const char *re, struct ByteProg *prog)
{
    return prog->bytelen++ + *re;
}

/* The store of an assignment whose value is used. */
int value(const char *re, struct ByteProg *prog)
{
    return (prog->bytelen = 5) + *re;
}

/* The pointer and the count of a subscript. */
char subscript(const char *re, struct ByteProg *prog, char *code)
{
    return (code + *re)[prog->bytelen++];
}

/* The arguments of a call (6.5.2.2p10). */
int arguments(const char *re, struct ByteProg *prog)
{
    return two(prog->bytelen++, *re);
}

/* An argument of a call and the other operand: the store is made before the call, and the
   read before the argument is evaluated or after the call. */
int call_plus(const char *re, struct ByteProg *prog)
{
    return one(prog->bytelen++) + *re;
}
