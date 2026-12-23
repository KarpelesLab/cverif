/* A function with internal linkage that one caller gives the address of an ordinary object
 * and another the address of a weak symbol: the pointer may be null, and the callee is
 * verified for a null one too.  Built with -DSTRONG the symbol is an ordinary one as well,
 * and no call passes a null pointer.
 * MUTANT 1: another value where the pointer is null. */
#ifdef STRONG
#define WEAK
#else
#define WEAK __attribute__((weak))
#endif
extern int weak_obj WEAK;
extern int obj;
static __attribute__((noinline)) int callee(int *p, int v) {
    if (!p)
#if MUTANT == 1
        return 78;
#else
        return 77;
#endif
    return *p + v;
}
int caller(int v) { return callee(&weak_obj, v); }
int other_caller(int v) { return callee(&obj, v + 1); }
