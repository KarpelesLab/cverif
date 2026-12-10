/* src.c with the length taken once, before the loop. */
__SIZE_TYPE__ strlen(const char *s);

__SIZE_TYPE__ f(char *s, int n)
{
    __SIZE_TYPE__ l = strlen(s);
    __SIZE_TYPE__ t = l;
    for (int i = 0; i < n; i++) {
        t = t * 3 + l;
        if (i == 50) {
            s[0] = 0;
        }
    }
    return t;
}
