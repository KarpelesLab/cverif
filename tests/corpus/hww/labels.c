/* GNU labels as values (issue #44): the dispatch table of a threaded interpreter, as
   MicroPython's py/vmentrytable.h builds it for mp_execute_bytecode.  Its words are the
   addresses of labels inside `dispatch`, which no proof ties to the labels: they must be in
   dispatch's code and are listed as not verified, never compared as 0. */

int dispatch(const unsigned char *ip, int acc) {
    static const void *const table[4] = {
        [0 ... 3] = &&op_default,
        [1] = &&op_inc,
        [2] = &&op_dbl,
    };
    for (;;) {
        goto *table[*ip++ & 3];
    op_inc:
        acc += 1;
        continue;
    op_dbl:
        acc *= 2;
        continue;
    op_default:
        return acc;
    }
}

int plain(int x) { return x + 1; }

/* An ordinary table next to it is compared as before. */
const int squares[4] = { 0, 1, 4, 9 };
