/* src.c as built with -fwrapv: g and f are the source's under that reading, and under the
   other one on every run it defines. */
__attribute__((noinline)) int h(int s)
{
    if (s) {
        __asm__ volatile("nop");
        return 1;
    }
    return 0;
}

int g(int x, int s)
{
    if (x != 0x7fffffff) {
        return s;
    }
    return h(s);
}

int f(int x, int s)
{
    return g(x, s) + 1;
}
