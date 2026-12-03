/* A load and a store through two pointers of different types: the compiler may order them
 * either way, and two builds that order them differently differ only when the two overlap. */
struct scope {
    unsigned short pad[17];
    unsigned short depth;
};
struct emit {
    unsigned char a[5];
    unsigned char pass;
    int depth;
    int x;
    struct scope *scope;
};

__attribute__((noinline)) void adjust(struct emit *e, int d) {
    if (e->pass == 1)
        return;
    e->depth += d;
    if (e->depth > e->scope->depth)
        e->scope->depth = e->depth;
}

int use(struct emit *e) {
    adjust(e, 1);
    return e->x;
}
