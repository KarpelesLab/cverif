/* Pointer arithmetic that leaves a string literal: nothing is said of where it lands, but
 * for the address one past the end (`end.c`).  "abc" has four bytes. */
#define NULL ((void *)0)
int two_past(int v) {
    const char *p = "abc" + 5;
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
