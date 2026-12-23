/* More undefined weak symbols than an object file is verified for in every way the link
 * may leave them undefined: nothing of the object is proved. */
#define NULL ((void *)0)
#define WEAK __attribute__((weak))
extern int a WEAK, b WEAK, c WEAK, d WEAK, e WEAK;
int first(int v) {
    if (&a)
        return v;
    return 77;
}
int others(int v) {
    return (&b != NULL) + (&c != NULL) + (&d != NULL) + (&e != NULL) + v;
}
int none(int v) {
    return v + 1;
}
