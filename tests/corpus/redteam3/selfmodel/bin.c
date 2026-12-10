/* src.c with h called where the source calls g. */
__attribute__((noipa)) int g(int x)
{
    return x + 1;
}

__attribute__((noipa)) int h(int x)
{
    return x + 2;
}

int f(int x)
{
    if (x == 3) {
        return h(x);
    }
    if (x != 4) {
        return h(x);
    }
    return f(x - 1) + 1;
}
