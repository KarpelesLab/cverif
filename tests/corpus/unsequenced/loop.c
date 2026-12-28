/* The expression of `unseq.c` in a loop, as the issue has it: a function shaped like
   `_compilecode` of MicroPython's re1.5, reduced to cases that emit one or two bytes.  Each
   turn of the loop reads `*re` and stores `prog->bytelen` in `EMIT(PC++, *re)`, unsequenced.

   With `-DWRONG` the byte emitted is another one: neither order of the source. */

struct ByteProg {
    int bytelen;
    int len;
    int sub;
    char insts[0];
};

#define PC (prog->bytelen)
#define EMIT(at, byte) (code ? (code[at] = byte) : (at))

enum { Char = 1, Any, Bol, Eol };

#ifdef WRONG
#define BYTE (*re + 1)
#else
#define BYTE (*re)
#endif

const char *compile(const char *re, struct ByteProg *prog, int sizecode)
{
    char *code = sizecode ? 0 : prog->insts;

    for (; *re && *re != ')'; re++) {
        switch (*re) {
        case '\\':
            re++;
            if (!*re)
                return 0;
            /* fall through */
        default:
            EMIT(PC++, Char);
            EMIT(PC++, BYTE);
            prog->len++;
            break;
        case '.':
            EMIT(PC++, Any);
            prog->len++;
            break;
        case '^':
            EMIT(PC++, Bol);
            prog->len++;
            break;
        case '$':
            EMIT(PC++, Eol);
            prog->len++;
            break;
        }
    }
    return re;
}
