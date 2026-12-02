/* Memory-model mutants: each MUTANT value builds a binary that a sound memory model must
 * reject when it is verified against the unmodified source (MUTANT undefined or 0). */
#ifndef MUTANT
#define MUTANT 0
#endif

extern int *ext_ptr(int *);
extern void ext_void(void);
extern void ext_take(int *);
extern int ext_int(int);

int mm_hidden_counter;
int mm_visible;
static int mm_static_cnt;

/* 1: the callee may return the address it was given; a store through the result changes v. */
int mm_stale_after_escape(void) {
    int v = 1;
    int *q = ext_ptr(&v);
#if MUTANT == 1
    int t = v;
    *q = 5;
    return t;
#else
    *q = 5;
    return v;
#endif
}

/* 2: a later call may modify a local whose address escaped earlier. */
int mm_stale_across_call(void) {
    int v = 1;
    ext_take(&v);
#if MUTANT == 2
    int t = v;
    ext_void();
    return t;
#else
    ext_void();
    return v;
#endif
}

/* 3: read through the returned pointer sees the local's current value. */
int mm_read_back(void) {
    int v = 1;
    int *q = ext_ptr(&v);
#if MUTANT == 3
    int t = *q;
    v = 9;
    return t;
#else
    v = 9;
    return *q;
#endif
}

/* 4: a hidden write to a global the source never touches. */
int mm_hidden_write(int x) {
#if MUTANT == 4
    mm_hidden_counter++;
#endif
    return x + 1;
}

/* 5: a hidden write before a call that does not return. */
extern void ext_die(int) __attribute__((noreturn));
void mm_hidden_before_noreturn(int x) {
#if MUTANT == 5
    mm_hidden_counter = x;
#endif
    ext_die(x);
}

/* 6: a hidden write through a pointer argument. */
int mm_wild_write(int *p, int x) {
#if MUTANT == 6
    p[1] = x;
#endif
    return *p + x;
}

/* 7: a non-static global must be reloaded after an external call. */
int mm_global_reload(void) {
    mm_visible = 3;
    ext_void();
#if MUTANT == 7
    return 3;
#else
    return mm_visible;
#endif
}

/* 8: stores to a global must be visible to the callee (not delayed past the call). */
void mm_store_before_call(int x) {
#if MUTANT == 8
    ext_void();
    mm_visible = x;
#else
    mm_visible = x;
    ext_void();
#endif
}

/* 9: partial initialisation: the initialised bytes must reach the callee. */
struct mm_pair {
    char tag;
    int value;
};
extern void ext_pair(struct mm_pair *);
void mm_partial_init(int x) {
    struct mm_pair p;
    p.tag = 1;
#if MUTANT == 9
    p.value = x + 1;
#else
    p.value = x;
#endif
    ext_pair(&p);
}

/* 10: two stores through possibly aliasing pointers of the same type keep their order. */
int mm_may_alias(int *a, int *b) {
#if MUTANT == 10
    *b = 2;
    *a = 1;
#else
    *a = 1;
    *b = 2;
#endif
    return *a;
}

/* 11: a load after a store through a possibly aliasing pointer must not be forwarded. */
int mm_no_forward(int *a, int *b) {
    *a = 1;
    *b = 2;
#if MUTANT == 11
    return 1;
#else
    return *a;
#endif
}

/* 12: char pointers alias everything. */
int mm_char_alias(int *a, unsigned char *c) {
    *a = 0x01020304;
    *c = 0;
#if MUTANT == 12
    return 0x01020304;
#else
    return *a;
#endif
}

/* 13: a static counter the source does update must be updated. */
int mm_static_counter(void) {
#if MUTANT == 13
    return mm_static_cnt + 1;
#else
    return ++mm_static_cnt;
#endif
}

/* 14: the pointer passed on must be the local's, with the local's contents. */
int mm_two_locals(int x) {
    int a = x, b = x + 1;
#if MUTANT == 14
    ext_take(&b);
    ext_take(&a);
#else
    ext_take(&a);
    ext_take(&b);
#endif
    return a + b;
}

/* 15: local address stored in a global, then a call: the callee may change the local. */
int *mm_gptr;
int mm_escape_via_global(void) {
    int v = 4;
    mm_gptr = &v;
    ext_void();
#if MUTANT == 15
    mm_gptr = 0;
    return 4;
#else
    int r = v;
    mm_gptr = 0;
    return r;
#endif
}
