/* Undefined weak symbols in an object file.  The link gives each of them the address of a
 * definition, or zero where nothing defines it, and the object says which: nothing does.
 * So the object's code is compared with the source for both, and for every choice among
 * several symbols.  Built with -DMUTANT=n, the code returns another value at the place
 * marked n: where a symbol's address is null (odd n in the first functions) or where it is
 * not. */
#define NULL ((void *)0)
#ifndef MUTANT
#define MUTANT 0
#endif
#define AT(n, x) return MUTANT == n ? (x) + 1 : (x)

extern int weak_x __attribute__((weak));
extern int weak_f(void) __attribute__((weak));
extern int pragma_x;
extern int pragma_f(void);
#pragma weak pragma_x
#pragma weak pragma_f

int weak_obj(int v) {
    if (&weak_x)
        AT(2, weak_x + v);
    AT(1, 77);
}
int weak_fn(int v) {
    if (weak_f)
        AT(4, weak_f() + v);
    AT(3, 77);
}
int weak_fn_reversed(int v) {
    if (&weak_f == NULL)
        AT(5, 77);
    AT(6, weak_f() + v);
}
int pragma_obj(int v) {
    if (&pragma_x)
        AT(8, pragma_x + v);
    AT(7, 77);
}
int pragma_fn(int v) {
    if (pragma_f)
        AT(10, pragma_f() + v);
    AT(9, 77);
}

/* Two symbols in one function: each of the four ways the link may leave them. */
int two_symbols(int v) {
    if (&weak_x) {
        if (&pragma_x)
            AT(11, weak_x + pragma_x + v);
        AT(12, weak_x - v);
    }
    if (&pragma_x)
        AT(13, pragma_x ^ v);
    AT(14, 77);
}

/* Used without a test: undefined where the link leaves the symbol undefined, and what the
 * source says where it is defined. */
int untested_call(int v) {
    AT(18, weak_f() + v);
}
int untested_read(int v) {
    AT(19, weak_x + v);
}

/* The address as a value: returned, and kept in the initial contents of an object the
 * program may change and of one it cannot.  (Mutant 20 has the two addresses of the
 * constant table the other way round: the same where the link defines both symbols or
 * neither.) */
int *address(void) {
#if MUTANT == 15
    return &pragma_x;
#else
    return &weak_x;
#endif
}
int *table[2] = {&weak_x, &pragma_x};
#if MUTANT == 20
int *const kept_table[2] = {&pragma_x, &weak_x};
#else
int *const kept_table[2] = {&weak_x, &pragma_x};
#endif
int kept(unsigned v) {
    if (kept_table[v & 1] == NULL)
        AT(16, 77);
    AT(17, v);
}
