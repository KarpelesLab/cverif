/* Pointer arithmetic that leaves a string literal: nothing is said of where it lands, one
 * past the end included (a pointer there points to no object). */
#define NULL ((void *)0)
int one_past(int v) {
    const char *p = "abc" + 4;
    if (p == NULL)
        return 77;
    return v;
}
int beyond(int v) {
    const char *p = "abc" + 100;
    if (p == NULL)
        return 77;
    return v;
}
int before(int v) {
    const char *p = "abc" - 1;
    if (p == NULL)
        return 77;
    return v;
}
