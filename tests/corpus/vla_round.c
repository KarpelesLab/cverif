/* The source of the hand-written code in vla_round.S: a byte stored into an array of
 * computed size through an address the code rounds down to 8 bytes, as gcc writes it. */
extern int sinkc(char *p, unsigned n);

int vr_dot(unsigned n, int c) {
    char a[n + 1];
    a[0] = c;
    a[n] = '.';
    return sinkc(a, n + 1);
}
