/* src.c read the second way, the truth of the secret taken with a branch on it. */
int g(int x, int s)
{
    if (x != 0x7fffffff) {
        return s;
    }
    if (s) {
        __asm__ volatile("nop");
        return 1;
    }
    return 0;
}

int f(int x, int s)
{
    return g(x, s) + 1;
}
