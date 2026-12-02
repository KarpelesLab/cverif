#include "frontend.h"

static const struct table primes = {4, 2, {2, 3, 5, 7}};
const struct table squares = {3, 1, {1, 4, 9}};

int use_inlines_b(int x) {
    return twice(x) - halve(x);
}

int table_cell(unsigned i) {
    return primes.cells[i & 3] + squares.cells[i % 3] + primes.count;
}

/* A structure initialised from a call to a function another unit defines. */
size_t span_len(const uint8_t *p, size_t n) {
    struct span s = make_span(p, n);
    return s.len;
}

/* Conditional directives between the arguments of a macro call. */
int pick(int a, int b) {
    return PICK(a,
        #if defined(FRONTEND_H)
        b,
        #else
        0,
        #endif
        1);
}

/* An attribute that is a statement. */
int classify(int v) {
    int r = 0;
    switch (v) {
        case 0:
            r += 10;
            __attribute__((fallthrough));
        case 1:
            r += 1;
            break;
        default:
            r = -1;
    }
    return r;
}

/* What the compiler predefines: its int32_t is the type the headers say. */
#if defined(__GNUC__) && !defined(__INT32_TYPE__)
#error "the compiler's predefined macros are missing"
#endif
int32_t add32(int32_t a, __INT32_TYPE__ b) {
    return a + b;
}

_Static_assert(sizeof(__INT_LEAST32_TYPE__) == 4 && __INT16_MAX__ == 32767, "predefined limits");
