/* As joinpure, with the running value kept in a register of its own (joinpure's binary
   computes it once, after the loop, which no relation at a cut point can say): the loop is
   proved, if at all, by the cuts at its joins.  The source calls strlen(s) again on every
   round, and round 50 changes the string; the binary (bin.c) keeps the value of the first
   call. */
__SIZE_TYPE__ strlen(const char *s);

__SIZE_TYPE__ f(char *s, int n)
{
    __SIZE_TYPE__ t = strlen(s);
    for (int i = 0; i < n; i++) {
        t = t * 3 + strlen(s);
        if (i == 50) {
            s[0] = 0;
        }
    }
    return t;
}
