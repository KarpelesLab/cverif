/* The source of `weak_named.S`: the addresses of `hook` and `flag` are null where the
 * link leaves them undefined, which the object's code does not test. */
#define WEAK __attribute__((weak))
extern void hook(void) WEAK;
extern int flag WEAK;
int called(int v) {
    if (hook)
        return v;
    return 81;
}
int tested(int v) {
    if (&flag)
        return v;
    return 82;
}
int plain(int v) {
    return v + 1;
}
