/* A patch as a reviewer sees it, with one source for each image: -DNEW is the new version.
 * What changed is `patched`, `quiet`, `asm_changed`, the object `knob`, the declaration of
 * `stop` and the line numbers below the first #ifdef; everything else says the same. */
#include <stdint.h>

struct obj {
    const void *type;
    int len;
};

#ifdef NEW
/* The new version has a few more lines here,
 * which moves everything below
 * down. */
__attribute__((noreturn))
#endif
void stop(int code);
void fail(int code, int line);
int ext(const void *p);

/* Laid out differently, with other comments: the same tokens. */
#ifdef NEW
int moved(int a,
          int b) /* new comment */
{
    // another one
    return a * 7 + ( b >> 2 );
}
#else
int moved(int a, int b) { return a * 7 + (b >> 2); }
#endif

/* The same text; its line number differs. */
int lined(int x) {
    if (x < 0)
        fail(x, __LINE__);
    return x + 1;
}

/* Assembly: compared as text. */
__attribute__((naked)) int asm_same(int x) {
    __asm volatile("adds r0, #1\n"
                   "bx lr\n");
}
__attribute__((naked)) int asm_changed(int x) {
#ifdef NEW
    __asm volatile("adds r0, #2\n"
                   "bx lr\n");
#else
    __asm volatile("adds r0, #1\n"
                   "bx lr\n");
#endif
}

/* The patch. */
__attribute__((noinline)) int patched(const struct obj *o) {
#ifdef NEW
    if (o->len < 2)
#else
    if (o->len == 0)
#endif
        fail(3, 0);
    return o->len;
}

/* Calls the patched function: its own code does what it did. */
int caller(const struct obj *o) { return patched(o) + ext(o); }

/* A changed function with a symbol of its own that the compiler may copy into its caller all
 * the same (at -O2 it does). */
int soft(const struct obj *o) {
#ifdef NEW
    return o->len + 11;
#else
    return o->len + 10;
#endif
}
int soft_caller(const struct obj *o) { return soft(o) ^ ext(o); }

/* A changed function that has no code of its own: its callers have it in place. */
static inline __attribute__((always_inline)) int quiet(const struct obj *o) {
#ifdef NEW
    return o->len * 3;
#else
    return o->len * 5;
#endif
}
int inliner(const struct obj *o) { return quiet(o) + ext(o); }

/* A changed constant. */
#ifdef NEW
static const int knob = 9;
#else
static const int knob = 4;
#endif
int reads_knob(int x) { return x + knob; }

/* A callee whose declaration changed (it does not return any more). */
int uses_stop(int x) {
    if (x > 100)
        stop(x);
    return x * 2;
}

/* Nothing to do with any of it. */
unsigned plain(unsigned a, unsigned b) { return (a >> 5) + (b << 3) + (unsigned)ext(0); }
