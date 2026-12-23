/* The address one past the end of an object is a valid pointer (C11 6.5.6p8) that compares
 * greater than a pointer to any of its elements (6.5.8p5), so it is not a null pointer:
 * every function here returns `v`, and the compilers delete the test.  Built with
 * -DMUTANT=n, function n returns 77, as if that address had been null. */
typedef unsigned int uintptr_t;
#define NULL ((void *)0)
#ifndef MUTANT
#define MUTANT 0
#endif
#define NULL_PATH(n) return MUTANT == n ? v : 77
#define OTHER_PATH(n) return MUTANT == n ? 77 : v

extern int arr[4];
extern int g;
static const int folded[4] = {1, 2, 3, 4};

/* A string literal: "abc" has four bytes. */
int lit_end(int v) {
    const char *p = "abc" + 4;
    if (p == NULL)
        NULL_PATH(1);
    OTHER_PATH(1);
}
int lit_end_not(int v) {
    if (!("abcdefgh" + 9))
        NULL_PATH(2);
    OTHER_PATH(2);
}
int lit_end_element(int v) {
    const char *p = &"abc"[4];
    if (NULL != p)
        OTHER_PATH(3);
    NULL_PATH(3);
}
int lit_end_bool(int v) {
    _Bool b = "abc" + 4;
    if (!b)
        NULL_PATH(4);
    OTHER_PATH(4);
}
int lit_end_integer(int v) {
    uintptr_t a = (uintptr_t)("abc" + 4);
    if (a == 0)
        NULL_PATH(5);
    OTHER_PATH(5);
}
int wide_end(int v) {
    const __WCHAR_TYPE__ *p = L"ab" + 3;
    if (p == NULL)
        NULL_PATH(6);
    OTHER_PATH(6);
}

/* A constant the compiler folded away. */
int constant_end(int v) {
    const int *p = folded + 4;
    if (p == NULL)
        NULL_PATH(7);
    OTHER_PATH(7);
}

/* An array and an object defined elsewhere. */
int array_end(int v) {
    int *p = arr + 4;
    if (p == NULL)
        NULL_PATH(8);
    OTHER_PATH(8);
}
int object_end(int v) {
    int *p = &g + 1;
    if (p == NULL)
        NULL_PATH(9);
    OTHER_PATH(9);
}
