/* Pointers to locals that a callee only borrows, and pointers it keeps.
 *
 * A compiler that sees the callee knows whether it keeps a pointer it is given.  When it
 * does not, the caller's local need not be in memory for later calls (GCC makes
 * b_len's last call a tail call, with the frame that held `len` already released).  When
 * it does, every later callee can reach the local and it must hold the right value. */
typedef unsigned int u32;

struct str {
    u32 len;
    const char *data;
};
struct node {
    struct node *next;
    int v;
};

extern int tail(const char *data, u32 len);
extern int use(void);
extern void ext_get(int *out);

static int *kept;
static struct node *kept_node;

/* --- callees --- */

__attribute__((noinline)) const char *get_data(const struct str *s, u32 *len) {
    *len = s->len;
    return s->data;
}

__attribute__((noinline)) void fill(int *p, u32 n) {
    while (n--) {
        *p++ = 0;
    }
}

/* Borrows through another function that borrows. */
__attribute__((noinline)) void fill4(int *p) {
    fill(p, 4);
}

__attribute__((noinline)) void keep(int *p) {
    kept = p;
}

__attribute__((noinline)) int *same(int *p) {
    return p;
}

/* Only reads through the pointer, but what it reads is a pointer. */
__attribute__((noinline)) void grab(struct node *n) {
    kept_node = n->next;
}

__attribute__((noinline)) int peek(void) {
    return (kept ? *kept : 0) + (kept_node ? kept_node->v : 0);
}

__attribute__((noinline)) void pass_on(int *p) {
    ext_get(p);
}

/* --- callers --- */

int b_len(const struct str *s) {
    u32 len;
    const char *d = get_data(s, &len);
#if MUTANT == 1
    return tail(d, len + 1);
#else
    return tail(d, len);
#endif
}

int b_fill(int x) {
    int a[4];
    fill4(a);
    a[1] = x;
#if MUTANT == 2
    return a[0] + a[1] + 1 + use();
#else
    return a[0] + a[1] + use();
#endif
}

/* The callee keeps the pointer: the store after the call is seen by `peek`. */
int b_keep(int x) {
    int v = x;
    keep(&v);
#if MUTANT == 3
    v = x + 2;
#else
    v = x + 1;
#endif
    int r = peek();
    kept = 0;
    return r;
}

/* The callee only reads through the pointer, and finds the local's own address there. */
int b_self(int x) {
    struct node n;
    n.next = &n;
    n.v = x;
    grab(&n);
#if MUTANT == 4
    n.v = x + 8;
#else
    n.v = x + 7;
#endif
    int r = peek();
    kept_node = 0;
    return r;
}

/* The pointer comes back and is kept by the caller. */
int b_same(int x) {
    int v = x;
    kept = same(&v);
#if MUTANT == 5
    v = x + 4;
#else
    v = x + 3;
#endif
    int r = peek();
    kept = 0;
    return r;
}

/* Handed on to code nobody sees. */
int b_pass(int x) {
    int v = x;
    pass_on(&v);
#if MUTANT == 6
    v += 2;
#else
    v += 1;
#endif
    return use() + v;
}
