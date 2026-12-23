/* Functions that test the address of a weak symbol the object does not define: the link
 * may leave it undefined, at address zero.  Built with -DNULLV=78 they return another value
 * there; with -DSTRONG the declarations are ordinary ones, and the compiler has no test. */
#ifdef STRONG
#define WEAK
#else
#define WEAK __attribute__((weak))
#endif
#ifndef NULLV
#define NULLV 77
#endif
extern int weak_x WEAK;
extern int weak_f(void) WEAK;
int weak_obj(int v) {
    if (&weak_x)
        return weak_x + v;
    return NULLV;
}
int weak_fn(int v) {
    if (weak_f)
        return weak_f() + v;
    return NULLV;
}
int plain(int v) {
    return v * 3;
}
