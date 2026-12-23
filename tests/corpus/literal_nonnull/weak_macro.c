/* A `#pragma weak` whose operand is the name of a macro: clang makes weak the symbol the
 * macro expands to, GCC the macro's own name (which is no symbol here).  The source alone
 * does not say which, so any symbol of the program may be weak, and the test of every
 * address stays.  Built with -DSTRONG there is no pragma, and both functions return `v`. */
#define NULL ((void *)0)
#ifndef STRONG
#define ALIAS named_by_macro
#pragma weak ALIAS
#endif
extern int named_by_macro;
extern int other_obj;
int through_the_macro(int v) {
    if (&named_by_macro == NULL)
        return 77;
    return v;
}
int another_object(int v) {
    if (&other_obj == NULL)
        return 77;
    return v;
}
