/* The address of an object or of a function is not a null pointer (C11 6.3.2.3p3), whatever
 * the object: every function here returns `v`, and the compilers delete the test, with the
 * object where nothing else uses it.  Built with -DMUTANT=n, function n returns 77, as if
 * the address had been null. */
typedef unsigned int uintptr_t;
#define NULL ((void *)0)
#ifndef MUTANT
#define MUTANT 0
#endif
#define NULL_PATH(n) return MUTANT == n ? v : 77
#define OTHER_PATH(n) return MUTANT == n ? 77 : v

struct S {
    int a;
    int b;
    char c[8];
};
extern struct S s;
extern int arr[4];
extern int g;
extern int h(void);
extern void sink(int *);
static const int folded[4] = {1, 2, 3, 4};
static int ghost;

/* A string literal. */
int lit_not(int v) {
    const char *p = "abcdefgh";
    if (!p)
        NULL_PATH(1);
    OTHER_PATH(1);
}
int lit_eq(int v) {
    const char *p = "abcdefgh";
    if (p == NULL)
        NULL_PATH(2);
    OTHER_PATH(2);
}
int lit_eq_reversed(int v) {
    const char *p = "abcdefgh";
    if (NULL == p)
        NULL_PATH(3);
    OTHER_PATH(3);
}
int lit_ne(int v) {
    const char *p = "abcdefgh";
    if (p != NULL)
        OTHER_PATH(4);
    NULL_PATH(4);
}
int lit_choice(int v) {
    const char *p = "abcdefgh";
    return (p ? v : 77) + (MUTANT == 5);
}
int lit_bool(int v) {
    _Bool b = "abcdefgh";
    return (b ? v : 77) + (MUTANT == 6);
}
int lit_value(int v) {
    const char *p = "abcdefgh";
    return (p != NULL) + v + (MUTANT == 7);
}
int lit_integer(int v) {
    uintptr_t p = (uintptr_t) "abcdefgh";
    if (p == 0)
        NULL_PATH(8);
    OTHER_PATH(8);
}
/* A byte inside the literal: its second, and its terminator. */
int lit_second(int v) {
    const char *p = "abc" + 1;
    if (p == NULL)
        NULL_PATH(9);
    OTHER_PATH(9);
}
int lit_terminator(int v) {
    const char *p = "abc" + 3;
    if (!p)
        NULL_PATH(10);
    OTHER_PATH(10);
}

/* An object with external linkage defined elsewhere, a member, an array that decays, an
 * element. */
int global(int v) {
    int *p = &g;
    if (p == NULL)
        NULL_PATH(11);
    OTHER_PATH(11);
}
int member(int v) {
    int *p = &s.b;
    if (p == NULL)
        NULL_PATH(12);
    OTHER_PATH(12);
}
int member_element(int v) {
    char *p = &s.c[3];
    if (!p)
        NULL_PATH(13);
    OTHER_PATH(13);
}
int decays(int v) {
    int *p = arr;
    if (p == NULL)
        NULL_PATH(14);
    OTHER_PATH(14);
}
int element(int v) {
    int *p = &arr[3];
    if (p == NULL)
        NULL_PATH(15);
    OTHER_PATH(15);
}

/* A function. */
int function(int v) {
    int (*p)(void) = h;
    if (p == NULL)
        NULL_PATH(16);
    OTHER_PATH(16);
}
int function_not(int v) {
    if (!h)
        NULL_PATH(17);
    OTHER_PATH(17);
}

/* A constant the compiler folds into the code, a static nothing reads. */
int constant(int v) {
    const int *p = folded;
    if (p == NULL)
        NULL_PATH(18);
    return v + folded[1] + (MUTANT == 18);
}
int constant_element(int v) {
    const int *p = &folded[3];
    if (!p)
        NULL_PATH(19);
    OTHER_PATH(19);
}
int unread_static(int v) {
    int *p = &ghost;
    if (p == NULL)
        NULL_PATH(20);
    OTHER_PATH(20);
}

/* A local, and a compound literal. */
int local(int v) {
    int x = v;
    sink(&x);
    int *p = &x;
    if (p == NULL)
        NULL_PATH(21);
    return x + (MUTANT == 21);
}
int compound(int v) {
    int *p = (int[]){1, 2, 3};
    if (p == NULL)
        NULL_PATH(22);
    OTHER_PATH(22);
}
