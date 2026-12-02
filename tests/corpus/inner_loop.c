/* A loop that is not proved by induction once inlined: it runs in a callee that the verifier
 * follows from its caller, where no cut point is placed.  (When the binary calls the callee
 * instead, the callee is proved on its own and the call matched as a call.)  Exploring it is
 * expensive (a division per iteration), so it is what the tests of the effort limits run
 * against. */

static unsigned gcd_loop(unsigned a, unsigned b) {
    while (b) {
        unsigned t = a % b;
        a = b;
        b = t;
    }
    return a;
}

unsigned gcd_of(unsigned a, unsigned b) {
    return gcd_loop(a, b) + 1;
}
