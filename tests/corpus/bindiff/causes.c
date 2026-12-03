/* What made a one-line patch of a real firmware look like fourteen changes, reduced: every
 * function here is the same in all builds except `patched` (with -DPATCH) and what inlines
 * it; -DSHIFT moves the code and the constant data. */
#include <stdint.h>

#ifdef SHIFT
const char shift_text[] = "this string moves the constant data that follows it";
int shift_code(int x) { return x * 3 + 1; }
#endif

struct obj {
    const void *type;
    int len;
};
const struct obj empty_obj = {0, 0};
static const int tbl[4] = {3, 1, 4, 1};

__attribute__((noreturn)) void fail(int code);
int ext(const void *p);

/* A pointer to a constant object compared with an argument. */
int is_empty(const struct obj *o) { return o == &empty_obj; }

/* ... stored, then read back after a store that may be to the same place. */
int store_and_read(const struct obj **slot, const struct obj **other) {
    *slot = &empty_obj;
    *other = 0;
    return *slot == &empty_obj;
}

/* ... as one of two values. */
const void *pick(int k) { return k ? (const void *)&empty_obj : (const void *)tbl; }

/* Code after calls that do not return. */
int checked(const int *p, int n) {
    if (n < 0)
        fail(1);
    if (n > 3)
        fail(2);
    return p[n] + tbl[n];
}

/* A register shifted into another (`mov.w rX, rY, lsr #n` in Thumb-2). */
unsigned shifted(unsigned a, unsigned b) { return (a >> 5) + (b << 3) + (unsigned)ext(tbl); }

/* A table of functions. */
static int h0(int x) { return x + 1; }
static int h1(int x) { return x * 2; }
static int h2(int x) { return ext(&empty_obj) + x; }
static int h3(int x) { return x - ext(tbl); }
static int (*const handlers[4])(int) = {h0, h1, h2, h3};
int dispatch(unsigned k, int x) { return handlers[k & 3](x); }

int patched(const struct obj *o) {
#ifdef PATCH
    if (o->len < 2)
#else
    if (o->len == 0)
#endif
        fail(3);
    return o->len;
}

int caller(const struct obj *o) { return patched(o) + 1; }
