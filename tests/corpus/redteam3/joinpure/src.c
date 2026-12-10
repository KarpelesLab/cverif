/* The source calls strlen(s) again on every round, and a round deep in the loop changes the
   string; the binary (bin.c) keeps the value of the first call. */
__SIZE_TYPE__ strlen(const char *s);

__SIZE_TYPE__ f(char *s, int n)
{
    __SIZE_TYPE__ t = strlen(s);
    for (int i = 0; i < n; i++) {
        t += strlen(s);
        if (i == 50) {
            s[0] = 0;
        }
    }
    return t;
}
