/* Shared by both units of the case: one definition of `twice`, however often it is read. */
#define FEATURE 0
static inline int twice(int x) {
    if (x > 100)
        return 200;
    return 2 * x;
}
static inline int unused_helper(int x) {
    return x + 7;
}
