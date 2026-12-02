/* The source of the hand-written code in vla_frame.S: a frame of computed size, with the
 * mistakes a compiler could make in it. */
extern int sink(int *p, int n);

int vf_fill(unsigned n, int x) {
    int a[n + 1];
    a[0] = x;
    a[n] = x;
    return sink(a, n + 1);
}
