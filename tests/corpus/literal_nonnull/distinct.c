/* Two different objects do not have the same address: two pointers compare equal only if
 * they point to the same object, or one points one past the end of an object and the other
 * to the start of the object that follows it (C11 6.5.9p6).  Every comparison here is of the
 * addresses of bytes of two different objects, of which no two can share their storage, so
 * each is false and every function returns `v`: the compilers compute them when they build
 * the code (GCC those of string literals, clang those of declared objects).  Built with
 * -DMUTANT=n, function n returns 77, as if the two addresses had been equal.
 *
 * Two string literals may share their storage (6.4.5p7), but a byte has one value: those
 * compared here would hold different bytes at the same address. */
typedef unsigned int uintptr_t;
#ifndef MUTANT
#define MUTANT 0
#endif
#define SAME_PATH(n) return MUTANT == n ? v : 77
#define OTHER_PATH(n) return MUTANT == n ? 77 : v

struct S {
    int a;
    int b;
    char c[8];
};
extern struct S s;
extern char arr[8];
extern int g, a, b;
extern void sink(const char *);
int here = 3;

/* Two string literals with other bytes. */
int lit_lit(int v) {
    if ("abcdefgh" == "ijklmnop")
        SAME_PATH(1);
    OTHER_PATH(1);
}
int lit_lit_ne(int v) {
    if ("abcdefgh" != "ijklmnop")
        OTHER_PATH(2);
    SAME_PATH(2);
}
int lit_lit_value(int v) {
    return ("abcdefgh" == "ijklmnop") + v + (MUTANT == 3) * 77;
}
int lit_lit_integer(int v) {
    if ((uintptr_t) "abcdefgh" == (uintptr_t) "ijklmnop")
        SAME_PATH(4);
    OTHER_PATH(4);
}
int lit_lit_kept(int v) {
    const char *p = "abcdefgh", *q = "ijklmnop";
    return (p == q ? 77 : v) + (MUTANT == 5) * 77;
}
/* The one cannot be the tail of the other where they are compared: the second byte of
 * "inner" and the first of "other", the starts of "xtal" and "tal", the third bytes of
 * "abcd" and "xbcd". */
int lit_inner(int v) {
    if ("inner" + 1 == "other")
        SAME_PATH(6);
    OTHER_PATH(6);
}
int lit_not_a_tail(int v) {
    if ("xtal" == "tal")
        SAME_PATH(7);
    OTHER_PATH(7);
}
int lit_offsets(int v) {
    if ("abcd" + 2 == "xbcd" + 2)
        SAME_PATH(8);
    OTHER_PATH(8);
}
/* A string literal and an object the program declares. */
int lit_object(int v) {
    if ("abc" == (char *)&g)
        SAME_PATH(9);
    OTHER_PATH(9);
}
int lit_object_ne(int v) {
    if ((char *)&g != "abc")
        OTHER_PATH(10);
    SAME_PATH(10);
}
int lit_element(int v) {
    if ("abc" == arr + 2)
        SAME_PATH(11);
    OTHER_PATH(11);
}
int lit_member(int v) {
    if ("abc" + 1 == s.c + 3)
        SAME_PATH(12);
    OTHER_PATH(12);
}
/* Two objects the program declares. */
int object_object(int v) {
    if (&a == &b)
        SAME_PATH(13);
    OTHER_PATH(13);
}
int object_object_ne(int v) {
    if (&a != &b)
        OTHER_PATH(14);
    SAME_PATH(14);
}
int member_object(int v) {
    if (&s.b == &g)
        SAME_PATH(15);
    OTHER_PATH(15);
}
/* One of the two has a place in the image: a literal another function returns, an object
 * this unit defines. */
const char *keep(void) {
    return "kept here";
}
int lit_kept_literal(int v) {
    if ("kept here" == "gone away")
        SAME_PATH(16);
    OTHER_PATH(16);
}
int lit_defined(int v) {
    if ((char *)&here == "abc")
        SAME_PATH(17);
    OTHER_PATH(17);
}
int object_defined(int v) {
    if (&here == &g)
        SAME_PATH(18);
    OTHER_PATH(18);
}
/* A variable of the function. */
int lit_local(int v) {
    char x[4] = "loc";
    sink(x);
    if (x == "abc")
        SAME_PATH(19);
    OTHER_PATH(19);
}
