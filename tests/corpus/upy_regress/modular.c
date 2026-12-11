/* Calls between functions that are each verified on their own. */

/* A loop that branches back to the function's own entry is not a call to itself. */
const unsigned char *skip_varint(const unsigned char *p) {
    while ((*p++) & 0x80) {
    }
    return p;
}

const unsigned char *skip_two(const unsigned char *p) {
    return skip_varint(skip_varint(p));
}

struct node {
    struct node *left, *right;
    int weight;
};

/* Recursion: the recursive calls are compared as calls. */
int tree_depth(const struct node *n) {
    if (!n) {
        return 0;
    }
    int l = tree_depth(n->left);
    int r = tree_depth(n->right);
    return (l > r ? l : r) + 1;
}

/* A callee the front end cannot model does not stop its callers. */
__attribute__((noinline)) int sum_first(const int *v, unsigned n) {
    int copy[n ? n : 1];
    int s = 0;
    for (unsigned i = 0; i < n; i++) {
        copy[i] = v[i];
    }
    for (unsigned i = 0; i < n; i++) {
        s += copy[i];
    }
    return s;
}

int sum_pair(const int *a, const int *b, unsigned n) {
    return sum_first(a, n) - sum_first(b, n);
}

/* A small callee the compiler is free to inline: the caller is then compared with the
 * callee's body in place. */
static int clamp8(int v) {
    return v < 0 ? 0 : v > 255 ? 255 : v;
}

int blend(int a, int b) {
    return clamp8(a + b) + clamp8(a - b);
}

struct pool {
    const struct pool *prev;
    unsigned total_prev;
    unsigned len;
    const unsigned char *lengths;
    const char *const *names;
};

const struct pool *last_pool;

/* The callee gets the address of a local and returns a pointer: the pointer-typed and
 * byte-typed loads that follow may not be confused with the local. */
__attribute__((noinline)) const struct pool *find_pool(unsigned *q) {
    const struct pool *p = last_pool;
    while (*q < p->total_prev) {
        p = p->prev;
    }
    *q -= p->total_prev;
    return p;
}

unsigned name_len(unsigned q) {
    const struct pool *p = find_pool(&q);
    return p->lengths[q];
}

const char *name_str(unsigned q) {
    const struct pool *p = find_pool(&q);
    return p->names[q];
}

/* Overflow-checking arithmetic. */
int checked_mul(int a, int b, int *out) {
    return __builtin_mul_overflow(a, b, out);
}

int checked_add(unsigned a, int b, short *out) {
    return __builtin_add_overflow(a, b, out) ? -1 : *out;
}

struct error_state {
    unsigned error;
    unsigned line;
};

void read_error_state(struct error_state *);
unsigned report_error(unsigned error, unsigned line);

__attribute__((noinline)) static void update_error_line(struct error_state *state, const unsigned *line) {
    if (state->line == 0) {
        state->line = *line;
    }
}

__attribute__((noinline)) static unsigned format_error(unsigned error, unsigned line) {
    return report_error(error, line);
}

unsigned process_error(const unsigned *line) {
    struct error_state state;
    read_error_state(&state);
    if (state.error == 0) {
        return 0;
    }
    update_error_line(&state, line);
    return format_error(state.error, state.line);
}

struct triple {
    unsigned first, second, third;
};

struct triple make_triple(unsigned);

/* A fresh result is written to the same machine stack slot on each iteration. */
unsigned sum_triples(unsigned n, unsigned offset) {
    unsigned sum = 0;
    for (unsigned i = 0; i < n; ++i) {
        struct triple value = make_triple(offset + i);
        sum += value.first + value.second;
    }
    return sum;
}
