/* g as src.c read the second way; f returns 42 where the first reading of g is undefined. */
int g(int x, int s)
{
    if (x != 0x7fffffff) {
        return s;
    }
    return s != 0;
}

int f(int x)
{
    if (x == 0x7fffffff) {
        return 42;
    }
    return g(x, 5) + 1;
}
