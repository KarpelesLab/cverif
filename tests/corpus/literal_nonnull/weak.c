/* The address of a weak symbol is a null pointer where the link leaves the symbol
 * undefined: its test is not deleted, by the compilers or by cverif.  Built with -DSTRONG
 * the declarations are ordinary ones, and every function returns `v`.
 *
 * The ways a declaration says so: the attribute after the declarator or before the
 * declaration, spelled `weak` or `__weak__`, at file scope or in a block; on a later
 * declaration of the same symbol; `weakref`; `#pragma weak`, and `_Pragma("weak ...")`, as
 * written or as a macro makes it.  A symbol declared with an asm label counts as one that
 * may be weak (the pragma names its identifier, of which the program keeps only the
 * symbol). */
#define NULL ((void *)0)
#ifdef STRONG
#define WEAK
#define WEAK_
#define WEAKREF(target) extern
#define LABEL(name)
#else
#define WEAK __attribute__((weak))
#define WEAK_ __attribute__((__weak__))
#define WEAKREF(target) static __attribute__((weakref(target)))
#define LABEL(name) __asm__(name)
#pragma weak pragma_obj
#pragma weak pragma_fn
_Pragma("weak operator_obj")
#define DO_PRAGMA(x) _Pragma(#x)
DO_PRAGMA(weak made_obj)
#endif
struct S {
    int a;
    int b;
};
extern int weak_obj WEAK;
extern struct S weak_struct WEAK;
extern int weak_arr[4] WEAK;
extern int weak_fn(void) WEAK;
extern int pragma_obj;
extern int pragma_fn(void);
#ifdef STRONG
extern int late_obj;
#else
extern int late_obj;
extern int late_obj __attribute__((weak));
#endif
extern int spelled_obj WEAK_;
WEAK extern int prefix_obj;
WEAKREF("weakref_target") int weakref_fn(void);
extern int labelled_obj LABEL("labelled_sym");
extern int operator_obj;
extern int made_obj;

int object(int v) {
    if (&weak_obj == NULL)
        return 77;
    return v;
}
int object_not(int v) {
    if (!&weak_obj)
        return 77;
    return v;
}
int member(int v) {
    int *p = &weak_struct.a;
    if (p == NULL)
        return 77;
    return v;
}
int decays(int v) {
    int *p = weak_arr;
    if (p)
        return v;
    return 77;
}
int function(int v) {
    if (weak_fn)
        return v;
    return 77;
}
int function_eq(int v) {
    int (*p)(void) = weak_fn;
    if (p == NULL)
        return 77;
    return v;
}
int pragma_object(int v) {
    if (&pragma_obj == NULL)
        return 77;
    return v;
}
int pragma_function(int v) {
    if (!pragma_fn)
        return 77;
    return v;
}
int declared_weak_later(int v) {
    if (&late_obj == NULL)
        return 77;
    return v;
}
int spelled_with_underscores(int v) {
    if (&spelled_obj == NULL)
        return 77;
    return v;
}
int attribute_first(int v) {
    if (&prefix_obj == NULL)
        return 77;
    return v;
}
int weak_reference(int v) {
    if (!weakref_fn)
        return 77;
    return v;
}
int asm_label(int v) {
    if (&labelled_obj == NULL)
        return 77;
    return v;
}
int block_scope_object(int v) {
    extern int block_obj WEAK;
    if (&block_obj == NULL)
        return 77;
    return v;
}
int block_scope_function(int v) {
    extern int block_fn(void) WEAK;
    if (!block_fn)
        return 77;
    return v;
}
int pragma_operator(int v) {
    if (&operator_obj == NULL)
        return 77;
    return v;
}
int pragma_operator_from_a_macro(int v) {
    if (!&made_obj)
        return 77;
    return v;
}
