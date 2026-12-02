/* Variable-length arrays and alloca: objects whose size is computed at run time. */
typedef unsigned int u32;
typedef unsigned char u8;
typedef void *obj_t;

void *memcpy(void *, const void *, u32);
void *memset(void *, int, u32);

extern int sink(int *p, int n);
extern int sink2(int *p, int *q, int n);
extern obj_t call_n(obj_t fun, u32 n, const obj_t *args);
extern void fill(u8 *buf, u32 len);
extern void emit(const char *s);
extern int ext_get(void);
extern void ext_work(void);

/* A prototype may leave the bound unspecified. */
int vp_sum(int n, int a[*]);

/* --- the shapes an interpreter's call paths are made of --- */

/* Arguments gathered into an array two longer than the count. */
obj_t vl_args(obj_t fun, obj_t self, obj_t a0, u32 n_args) {
    obj_t args[n_args + 2];
    args[0] = fun;
    args[1] = self;
#if MUTANT == 1
    return call_n(fun, n_args + 1, args);
#else
    return call_n(fun, n_args + 2, args);
#endif
}

/* A byte buffer a callee fills. */
u32 vl_buf(u32 len) {
    u8 buf[len];
    fill(buf, len);
    return buf[0];
}

/* A string copied to the stack and terminated. */
void vl_str(const char *str, u32 len) {
    char *s = __builtin_alloca(len + 1);
    memcpy(s, str, len);
#if MUTANT == 2
    s[len + 1] = 0;
#elif MUTANT == 3
    s[len] = 1;
#else
    s[len] = 0;
#endif
    emit(s);
}

/* --- sizes --- */

/* A bound the compiler can see is a constant. */
static inline int with_n(int n, int x) {
    int a[n];
    a[0] = x;
    a[n - 1] = x + 1;
    return sink(a, n);
}
int vl_const(int x) {
#if MUTANT == 4
    return with_n(5, x);
#else
    return with_n(4, x);
#endif
}

u32 vl_sizeof(u32 n) {
    int a[n];
    a[0] = 0;
#if MUTANT == 5
    return sizeof a + sink(a, n) + 4;
#else
    return sizeof a + sink(a, n);
#endif
}

u32 vl_count(u32 n) {
    short a[n + 3];
    return sizeof a / sizeof a[0];
}

/* --- contents --- */

int vl_two_elems(int n, int x, int y) {
    int a[n + 2];
    a[0] = x;
#if MUTANT == 6
    a[n] = y;
#else
    a[n + 1] = y;
#endif
    return sink(a, n + 2);
}

/* Too short: the last store lands outside what the binary allocated.  (One element short is
   not always a difference: the store may land in padding the binary leaves above the array.) */
int vl_short(u32 n, int x) {
#if MUTANT == 7
    int a[n / 2 + 1];
#else
    int a[n + 2];
#endif
    a[n + 1] = x;
    a[0] = x;
    return sink(a, n + 2) + a[n + 1];
}

/* Never handed out: a private scratch array. */
int vl_private(u32 n, int x, int y) {
    int a[n + 1];
    a[0] = x;
    a[n] = y;
    return a[0] + a[n];
}

/* What the callee wrote is read back. */
int vl_read_back(u32 n, u32 i) {
    int a[n];
    sink(a, n);
    if (i < n) {
#if MUTANT == 8
        return a[0];
#else
        return a[i];
#endif
    }
    return 0;
}

/* An ordinary local and an array of dynamic size, both visible to the callee. */
int vl_with_local(int n) {
    int k = n;
    int a[n];
    a[0] = 7;
    return sink2(a, &k, n) + k;
}

int vl_two(int n, int m) {
    int a[n];
    int b[m];
    a[0] = 1;
    b[0] = 2;
#if MUTANT == 9
    return sink2(b, a, n);
#else
    return sink2(a, b, n);
#endif
}

/* --- parameters --- */

int vp_sum(int n, int a[n]) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s += a[i];
    return s;
}

int vp_first(int n, int a[static n]) {
    return a[0] + n;
}

int vp_matrix_row(int n, int m, int a[n][4]) {
    return a[m][1];
}

/* --- scopes --- */

/* The array of a block is gone after it; the next block reuses the stack. */
int vl_blocks(int n) {
    int r;
    {
        int a[n];
        a[0] = 1;
        r = sink(a, n);
    }
    {
        int b[n + 1];
        b[0] = 2;
        r += sink(b, n + 1);
    }
    ext_work();
    return r;
}

/* A new array on every iteration. */
int vl_loop(int n, int k) {
    int r = 0;
    for (int j = 0; j < k; j++) {
        int a[n];
        a[0] = j;
        r += sink(a, n);
    }
    return r;
}

int vl_break(int n) {
    int r = 0;
    for (;;) {
        int a[n];
        a[0] = r;
        r = sink(a, n);
        if (r > 3)
            break;
        ext_work();
        return r;
    }
    ext_work();
    return r + 1;
}

int vl_goto(int n) {
    int r;
    {
        int a[n];
        a[0] = 5;
        r = sink(a, n);
        if (r)
            goto out;
        a[0] = 6;
        r = sink(a, n);
    }
    ext_work();
out:
    ext_work();
    return r;
}

/* --- alloca --- */

/* Lives to the end of the function, wherever it was called. */
int vl_alloca(u32 n, int c) {
    int *p = 0;
    if (c) {
        p = __builtin_alloca(n * sizeof(int));
        p[0] = c;
    }
    ext_work();
    return p ? sink(p, n) : 0;
}

int vl_alloca_align(u32 n) {
    u8 *p = __builtin_alloca_with_align(n, 64);
    memset(p, 0, n);
    fill(p, n);
    return p[0];
}

int vl_alloca_fixed(int x) {
    int *p = __builtin_alloca(16);
    p[0] = x;
#if MUTANT == 10
    p[3] = x + 1;
#else
    p[3] = x;
#endif
    return sink(p, 4);
}

/* --- variable bounds in a type name --- */

/* The size of a variably modified type is computed at run time. */
u32 vl_sizeof_type(u32 n) {
#if MUTANT == 11
    return sizeof(int[n + 1]);
#else
    return sizeof(int[n]);
#endif
}

/* The bound is evaluated: its side effects happen. */
u32 vl_sizeof_effect(u32 n) {
    u32 s = sizeof(u8[ext_get() + n]);
#if MUTANT == 12
    return s + 1;
#else
    return s;
#endif
}

/* A compile-time check spelt as an array bound the compiler folds (addresses of distinct
 * objects), as interpreters write their "static assert in an expression". */
const int type_a = 1, type_b = 2;
#define CHECK_NONCONST(cond) ((void)sizeof(char[1 - 2 * !(cond)]))
#define IS_TYPE(o, t) (CHECK_NONCONST((t) != &type_b), *(const int *const *)(o) == (t))
int vl_assert_expr(const void *o) {
#if MUTANT == 13
    return IS_TYPE(o, &type_a) ? 1 : 3;
#else
    return IS_TYPE(o, &type_a) ? 1 : 2;
#endif
}
