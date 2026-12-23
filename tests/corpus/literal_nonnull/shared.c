/* Comparisons of two addresses whose result C leaves to where the implementation puts the
 * objects:
 *
 * - two string literals with the same bytes, which may be one array or two, and a literal
 *   that may be the tail of another (C11 6.4.5p7: "it is unspecified whether these arrays
 *   are distinct");
 * - the address one past the end of an object and the address of another, which are equal
 *   exactly where the second "happens to immediately follow the first" (6.5.9p6).
 *
 * Each function returns `v` where the two are equal and 77 where they are not, so the two
 * answers show.  (`either` returns `v` for both.)
 *
 * -DASSUME=0 or 1: the comparison is not made, and the function is built for that answer:
 *            a binary that holds neither object and assumes one of the answers.
 * -DMUTANT:  the comparison is made, and each function returns the value of the other
 *            answer.
 * -DKEEP:    the image holds the two literals of `tail`, whatever `tail` does. */
#ifdef ASSUME
#define UNSPECIFIED(c) (ASSUME)
#else
#define UNSPECIFIED(c) (c)
#endif
#ifdef MUTANT
#define RESULT(c) (UNSPECIFIED(c) ? 77 : v)
#else
#define RESULT(c) (UNSPECIFIED(c) ? v : 77)
#endif
extern int first, second;
extern const char *elsewhere(void);

/* Two literals with the same bytes. */
int same(int v) {
    return RESULT("shared" == "shared");
}
/* One with the bytes of the other unit's (`distinct_defs.c`), which that unit returns. */
int same_elsewhere(int v) {
    return RESULT(elsewhere() == "elsewhere");
}
/* A literal that may be the tail of another. */
int tail(int v) {
    return RESULT("a tail" + 2 == "tail");
}
/* One past the end of an object, and the start of another. */
int follows(int v) {
    return RESULT(&first + 1 == &second);
}
int lit_follows(int v) {
    return RESULT("lend" + 5 == "next");
}
/* Either answer gives the same. */
int either(int v) {
    return UNSPECIFIED("either" == "either") ? v : v;
}
#ifdef KEEP
/* Functions that return the literals of `tail`: the image then holds them, the one in the
 * other or the two apart, as the compiler and the linker had it. */
const char *whole(void) {
    return "a tail";
}
const char *part(void) {
    return "tail";
}
#endif
